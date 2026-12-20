//! 字符串注册表值和按名称选择的删除事务。缺失、权限错误与类型错误分别处理。
//! 单元测试统一走线程隔离的内存实现，绝不读写当前用户的真实配置。

use anyhow::{Context, Result};

/// 只保留符合条件的名称与键的修改时间。避免读取、显示或序列化值数据。
#[derive(Default, PartialEq, Eq)]
pub(crate) struct ValueNames {
    names: Vec<String>,
    revision: u64,
}

impl ValueNames {
    pub(crate) fn len(&self) -> usize {
        self.names.len()
    }

    fn check(&self, current: &Self) -> Result<()> {
        anyhow::ensure!(self == current, "确认后注册表记录有变化，请重新检查");
        Ok(())
    }
}

pub(crate) fn hkcu_value_names(key: &str, matches: fn(&str) -> bool) -> Result<ValueNames> {
    backend::names(key, matches).context("无法枚举当前用户的注册表值名")
}

pub(crate) fn remove_hkcu_values(
    key: &str,
    matches: fn(&str) -> bool,
    expected: &ValueNames,
) -> Result<()> {
    backend::remove(key, matches, expected).context("未能提交清理操作")
}

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub(crate) enum Hive {
    CurrentUser,
    Machine,
    Users,
}

#[cfg(all(windows, not(test)))]
mod backend {
    use super::*;
    use std::io::ErrorKind;
    use winreg::{RegKey, enums::*};

    fn root(hive: Hive) -> RegKey {
        match hive {
            Hive::CurrentUser => RegKey::predef(HKEY_CURRENT_USER),
            Hive::Machine => RegKey::predef(HKEY_LOCAL_MACHINE),
            Hive::Users => RegKey::predef(HKEY_USERS),
        }
    }

    fn optional<T>(result: std::io::Result<T>) -> Result<Option<T>> {
        match result {
            Ok(value) => Ok(Some(value)),
            Err(err) if err.kind() == ErrorKind::NotFound => Ok(None),
            Err(err) => Err(err.into()),
        }
    }

    fn selected(key: &RegKey, matches: fn(&str) -> bool) -> Result<ValueNames> {
        use std::ptr::null_mut;
        use windows_sys::Win32::System::Registry::RegEnumValueW;

        let info = key.query_info()?;
        let time = &info.last_write_time;
        let revision = (u64::from(time.dwHighDateTime) << 32) | u64::from(time.dwLowDateTime);
        let mut buf = vec![0u16; info.max_value_name_len as usize + 1];
        let mut names = Vec::new();
        for index in 0..info.values {
            let mut len = buf.len() as u32;
            // SAFETY: 持有已打开的键，长度以 UTF-16 单元计。数据与类型输出均为空。
            let status = unsafe {
                RegEnumValueW(
                    key.raw_handle(),
                    index,
                    buf.as_mut_ptr(),
                    &mut len,
                    null_mut(),
                    null_mut(),
                    null_mut(),
                    null_mut(),
                )
            };
            if status != 0 {
                return Err(std::io::Error::from_raw_os_error(status as i32).into());
            }
            let name = String::from_utf16(&buf[..len as usize])?;
            if matches(&name) {
                names.push(name);
            }
        }
        names.sort_unstable();
        Ok(ValueNames { names, revision })
    }

    pub(super) fn names(path: &str, matches: fn(&str) -> bool) -> Result<ValueNames> {
        let key = optional(root(Hive::CurrentUser).open_subkey_with_flags(path, KEY_QUERY_VALUE))?;
        key.map_or_else(|| Ok(ValueNames::default()), |key| selected(&key, matches))
    }

    pub(super) fn remove(
        path: &str,
        matches: fn(&str) -> bool,
        expected: &ValueNames,
    ) -> Result<()> {
        let tx = winreg::transaction::Transaction::new()?;
        let key = root(Hive::CurrentUser).open_subkey_transacted_with_flags(
            path,
            &tx,
            KEY_QUERY_VALUE | KEY_SET_VALUE,
        )?;
        expected.check(&selected(&key, matches)?)?;
        for name in &expected.names {
            key.delete_value(name)?;
        }
        drop(key);
        tx.commit()?;
        Ok(())
    }

    pub(super) fn read(hive: Hive, key: &str, name: &str) -> Result<Option<String>> {
        let Some(key) = optional(root(hive).open_subkey_with_flags(key, KEY_QUERY_VALUE))? else {
            return Ok(None);
        };
        let Some(raw) = optional(key.get_raw_value(name))? else {
            return Ok(None);
        };
        anyhow::ensure!(
            raw.vtype == REG_SZ,
            "注册表值 {name} 不是字符串，已中止修改"
        );
        Ok(Some(winreg::types::FromRegValue::from_reg_value(&raw)?))
    }

    pub(super) fn write(hive: Hive, key: &str, name: &str, value: Option<&str>) -> Result<()> {
        if let Some(value) = value {
            let (key, _) = root(hive).create_subkey_with_flags(key, KEY_SET_VALUE)?;
            key.set_value(name, &value)?;
        } else if let Some(key) = optional(root(hive).open_subkey_with_flags(key, KEY_SET_VALUE))? {
            optional(key.delete_value(name))?;
        }
        Ok(())
    }
}

#[cfg(all(not(windows), not(test)))]
mod backend {
    use super::*;
    pub(super) fn names(_: &str, _: fn(&str) -> bool) -> Result<ValueNames> {
        anyhow::bail!("仅支持 Windows")
    }
    pub(super) fn remove(_: &str, _: fn(&str) -> bool, _: &ValueNames) -> Result<()> {
        anyhow::bail!("仅支持 Windows")
    }
    pub(super) fn read(_: Hive, _: &str, _: &str) -> Result<Option<String>> {
        Ok(None)
    }
    pub(super) fn write(_: Hive, _: &str, _: &str, _: Option<&str>) -> Result<()> {
        anyhow::bail!("注册表写入仅支持 Windows")
    }
}

pub(crate) fn machine_string(key: &str, name: &str) -> Result<Option<String>> {
    backend::read(Hive::Machine, key, name)
}

pub fn set_hkcu_string(key: &str, name: &str, value: &str) -> Result<()> {
    backend::write(Hive::CurrentUser, key, name, Some(value))
}

pub fn delete_hkcu_value(key: &str, name: &str) -> Result<()> {
    backend::write(Hive::CurrentUser, key, name, None)
}

pub fn try_get_hkcu_string(key: &str, name: &str) -> Result<Option<String>> {
    backend::read(Hive::CurrentUser, key, name)
}

pub fn get_hkcu_string(key: &str, name: &str) -> Option<String> {
    try_get_hkcu_string(key, name).ok().flatten()
}

/// 一个确定的字符串值。预检和提交均通过它访问注册表，区分读取失败和不存在。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Value {
    pub hive: Hive,
    pub key: &'static str,
    pub name: &'static str,
}

impl Value {
    pub fn read(self) -> Result<Option<String>> {
        backend::read(self.hive, self.key, self.name)
            .with_context(|| format!("无法读取 {:?}\\{}\\{}", self.hive, self.key, self.name))
    }

    fn replace(self, value: Option<&str>) -> Result<()> {
        backend::write(self.hive, self.key, self.name, value)
            .with_context(|| format!("无法更新 {:?}\\{}\\{}", self.hive, self.key, self.name))
    }

    fn check(self, expected: Option<&str>) -> Result<()> {
        anyhow::ensure!(
            self.read()?.as_deref() == expected,
            "注册表值已改变：{:?}\\{}\\{}",
            self.hive,
            self.key,
            self.name
        );
        Ok(())
    }
}

struct Edit {
    target: Value,
    before: Option<String>,
    after: Option<String>,
}

#[derive(Default)]
pub(crate) struct Batch(Vec<Edit>);

impl Batch {
    pub fn stage(&mut self, target: Value, before: Option<String>, after: Option<String>) {
        self.0.push(Edit {
            target,
            before,
            after,
        });
    }

    pub fn changed(&self) -> bool {
        self.0.iter().any(|e| e.before != e.after)
    }

    /// 只撤回本次确实写过的值。若又被外部修改，则报告冲突并保留外部值。
    pub fn commit_with<T>(&self, finish: impl FnOnce() -> Result<T>) -> Result<T> {
        let mut written = Vec::new();
        let result = (|| {
            for edit in &self.0 {
                edit.target.check(edit.before.as_deref())?;
                if edit.before != edit.after {
                    edit.target.replace(edit.after.as_deref())?;
                    written.push(edit);
                    edit.target.check(edit.after.as_deref())?;
                }
            }
            finish()
        })();
        result.map_err(|mut error| {
            for edit in written.into_iter().rev() {
                if let Err(e) = edit
                    .target
                    .check(edit.after.as_deref())
                    .and_then(|_| edit.target.replace(edit.before.as_deref()))
                    .and_then(|_| edit.target.check(edit.before.as_deref()))
                {
                    error = error.context(format!("注册表回滚失败：{e:#}"));
                }
            }
            error
        })
    }
}

#[cfg(test)]
pub(crate) fn fail_next_write(hive: Hive) {
    backend::FAIL_ON.with(|fail| fail.set(Some(hive)));
}

#[cfg(test)]
mod backend {
    use super::*;
    use std::{cell::RefCell, collections::HashMap};

    type Entries = HashMap<(Hive, String, String), String>;
    thread_local! {
        pub(super) static FAIL_ON: std::cell::Cell<Option<Hive>> = const { std::cell::Cell::new(None) };
        static VALUES: RefCell<Entries> = RefCell::default();
        static REVISION: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    }

    pub(super) fn names(path: &str, matches: fn(&str) -> bool) -> Result<ValueNames> {
        let mut names: Vec<_> = VALUES.with_borrow(|map| {
            map.keys()
                .filter(|(hive, key, name)| {
                    *hive == Hive::CurrentUser && key == path && matches(name)
                })
                .map(|(_, _, name)| name.clone())
                .collect()
        });
        names.sort_unstable();
        Ok(ValueNames {
            names,
            revision: REVISION.get(),
        })
    }

    pub(super) fn remove(
        path: &str,
        matches: fn(&str) -> bool,
        expected: &ValueNames,
    ) -> Result<()> {
        expected.check(&names(path, matches)?)?;
        for name in &expected.names {
            write(Hive::CurrentUser, path, name, None)?;
        }
        Ok(())
    }

    pub(super) fn read(hive: Hive, key: &str, name: &str) -> Result<Option<String>> {
        Ok(VALUES.with_borrow(|map| map.get(&(hive, key.into(), name.into())).cloned()))
    }

    pub(super) fn write(hive: Hive, key: &str, name: &str, value: Option<&str>) -> Result<()> {
        if FAIL_ON.with(|fail| fail.get() == Some(hive)) {
            FAIL_ON.with(|fail| fail.set(None));
            anyhow::bail!("测试模拟注册表拒绝写入");
        }
        VALUES.with_borrow_mut(|map| {
            let id = (hive, key.into(), name.into());
            match value {
                Some(value) => map.insert(id, value.into()),
                None => map.remove(&id),
            }
        });
        REVISION.set(REVISION.get() + 1);
        Ok(())
    }
}
