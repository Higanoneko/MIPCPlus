//! 清理当前用户的跨设备配对。只在用户请求预览或重置时查询，不进入自动探测或诊断导出。
use super::{PatchOp, run_patch};
use crate::{
    i18n::{Lang, tr},
    infra::{lock, registry},
};
use anyhow::{Context, Result, ensure};

const KEY: &str = r"Software\MI\AIoT\MiSharedAuth";

fn is_pairing(name: &str) -> bool {
    name.get(..4)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("bind"))
}

/// 名称只用于提交前核对，界面和日志只展示总数。
pub struct PairingReset(registry::ValueNames);

pub fn prepare_pairing_reset() -> Result<Option<PairingReset>> {
    let names = registry::hkcu_value_names(KEY, is_pairing)?;
    Ok((names.len() != 0).then_some(PairingReset(names)))
}

impl PairingReset {
    pub fn summary(&self, lang: Lang) -> String {
        tr("pairing.summary", lang).replace("{count}", &self.0.len().to_string())
    }

    pub fn description(&self, lang: Lang) -> String {
        format!("{}\n\n{}", self.summary(lang), tr("pairing.warning", lang))
    }

    pub fn execute(self, lang: Lang) -> Result<Vec<String>> {
        lock::exclusive(r"Local\MIPCPlus.PairingReset", || {
            let mut log = Vec::new();
            // 不按进程名强制关闭另一客户端或其他用户的应用，也不重试已确认的删除。
            run_patch(
                &PatchOp::new(&[], true),
                &mut log,
                || {
                    registry::remove_hkcu_values(KEY, is_pairing, &self.0)?;
                    #[cfg(not(test))]
                    std::thread::sleep(std::time::Duration::from_secs(1));
                    verify_clear()
                },
                |_| vec![tr("pairing.done", lang).into()],
            )?;
            Ok(log)
        })
    }
}

fn verify_clear() -> Result<()> {
    ensure!(
        prepare_pairing_reset()
            .context("清理已提交，但无法复查配对状态")?
            .is_none(),
        "清理后又检测到配对记录。请退出电脑管家和小米互联后重新检查。"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use registry::{Hive, fail_next_write, get_hkcu_string, set_hkcu_string};

    // 两个测试各有独立的模拟注册表，但共用 Windows 操作锁。
    static RESET: std::sync::Mutex<()> = std::sync::Mutex::new(());

    #[test]
    fn reset_only_removes_current_user_pairings_and_is_idempotent() {
        let _guard = RESET.lock().unwrap();
        assert!(prepare_pairing_reset().unwrap().is_none());
        for name in ["bind", "BiNd_test", "unbind", "other", "配对", ""] {
            set_hkcu_string(KEY, name, "fixture").unwrap();
        }
        set_hkcu_string("elsewhere", "bind", "untouched").unwrap();
        let plan = prepare_pairing_reset().unwrap().unwrap();
        for lang in [Lang::Zh, Lang::En] {
            let description = plan.description(lang);
            assert!(description.contains('2'));
            assert!(!description.contains("BiNd_test") && !description.contains("fixture"));
        }
        drop(plan); // 取消确认不能写入。
        let plan = prepare_pairing_reset().unwrap().unwrap();
        assert_eq!(plan.0.len(), 2);
        plan.execute(Lang::Zh).unwrap();
        assert!(prepare_pairing_reset().unwrap().is_none());
        for name in ["unbind", "other", "配对", ""] {
            assert_eq!(get_hkcu_string(KEY, name).as_deref(), Some("fixture"));
        }
        assert_eq!(
            get_hkcu_string("elsewhere", "bind").as_deref(),
            Some("untouched")
        );
    }

    #[test]
    fn stale_confirmation_and_failed_writes_leave_pairings_intact() {
        let _guard = RESET.lock().unwrap();
        set_hkcu_string(KEY, "bind", "first").unwrap();
        let plan = prepare_pairing_reset().unwrap().unwrap();
        set_hkcu_string(KEY, "bind", "replacement").unwrap();
        assert!(plan.execute(Lang::Zh).is_err());
        let plan = prepare_pairing_reset().unwrap().unwrap();
        set_hkcu_string(KEY, "bind_new", "new").unwrap();
        assert!(plan.execute(Lang::Zh).is_err());
        let plan = prepare_pairing_reset().unwrap().unwrap();
        fail_next_write(Hive::CurrentUser);
        assert!(plan.execute(Lang::Zh).is_err());
        assert_eq!(get_hkcu_string(KEY, "bind").as_deref(), Some("replacement"));
        assert_eq!(get_hkcu_string(KEY, "bind_new").as_deref(), Some("new"));
        assert!(verify_clear().is_err());
    }
}
