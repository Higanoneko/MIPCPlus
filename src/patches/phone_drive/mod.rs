//! 6.0 手机盘（电脑访问手机）的运行时机型守卫。
//!
//! `MiSmartShareDLL.dll` 的 `DistFileBusinessMgr::Init` 在检查机型白名单后，用一条
//! 条件跳转决定是否进入支持路径。这里只把该跳转改成无条件跳转，不改机型、名单或驱动。
//! 定位以日志字符串为锚点，必须唯一命中预期指令形态，否则一律放弃。

use super::smart_share::guard::{Site, analyze, edit_bytes};
use crate::{
    install::{FileChange, FilePlan, FileSnapshot},
    patches::{PatchOutcome, PatchState},
};
use anyhow::{Context, Result, bail, ensure};
use std::path::Path;

pub const TARGET_DLL: &str = "MiSmartShareDLL.dll";
pub const FEATURE_KEY: &str = "PhoneDrive";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Status {
    pub state: PatchState,
    pub note: Option<String>,
}

/// 只有明确不兼容的可选组件允许全选时跳过。文件或备份错误必须向上传递。
pub(crate) enum Preparation {
    Change(FileChange),
    Unchanged,
    Incompatible(String),
}

pub fn current_state(path: &Path) -> Result<Status> {
    let snapshot = FileSnapshot::read(path)?;
    let (state, note) = match analyze(snapshot.bytes()) {
        Err(error) => (PatchState::Incompatible, Some(format!("{error:#}"))),
        Ok(site) => match check_backup(&snapshot, &site) {
            Err(error) => {
                let state = if snapshot.backup().is_none() {
                    PatchState::NeedsRecovery
                } else {
                    PatchState::External
                };
                (state, Some(format!("{error:#}")))
            }
            Ok(()) if site.applied => (PatchState::Applied, None),
            Ok(()) => (PatchState::Original, None),
        },
    };
    Ok(Status { state, note })
}

/// 备份必须能解释整个当前文件，不能拿另一版 DLL 覆盖更新后的程序。
fn check_backup(snapshot: &FileSnapshot, site: &Site) -> Result<()> {
    if !site.applied {
        ensure!(
            !snapshot.has_distinct_backup(),
            "手机盘组件与原始备份不匹配"
        );
        return Ok(());
    }
    let current = snapshot.bytes();
    let original = snapshot.original()?;
    let range = site.offset..site.offset + site.original.len();
    ensure!(
        original.get(range.clone()) == Some(&site.original[..])
            && original[..range.start] == current[..range.start]
            && original[range.end..] == current[range.end..],
        "手机盘组件已被外部修改或升级，备份与当前文件不匹配"
    );
    Ok(())
}

pub(crate) fn prepare_selected(path: &Path, apply: bool) -> Result<Preparation> {
    let snapshot = FileSnapshot::read(path)?;
    let site = match analyze(snapshot.bytes()) {
        Ok(site) => site,
        Err(error) => return Ok(Preparation::Incompatible(format!("{error:#}"))),
    };
    check_backup(&snapshot, &site)?;
    if site.applied == apply {
        return Ok(Preparation::Unchanged);
    }
    if !apply {
        return Ok(Preparation::Change(snapshot.restore()?));
    }

    let mut change = snapshot.edit();
    edit_bytes(&mut change.after, &site, apply);
    let verified = analyze(&change.after).context("手机盘功能补丁写入后无法复核")?;
    ensure!(
        verified.applied == apply && verified.offset == site.offset,
        "手机盘功能补丁写入后状态不一致，已中止"
    );
    Ok(Preparation::Change(change))
}

fn update(path: &Path, apply: bool) -> Result<PatchOutcome> {
    match prepare_selected(path, apply)? {
        Preparation::Change(change) => FilePlan::new([change], PatchOutcome::Patched).commit(),
        Preparation::Unchanged => Ok(PatchOutcome::AlreadyPatched),
        Preparation::Incompatible(reason) => bail!("手机盘组件不兼容：{reason}"),
    }
}

pub fn apply(path: &Path) -> Result<PatchOutcome> {
    update(path, true)
}

pub fn revert(path: &Path) -> Result<()> {
    update(path, false).map(|_| ())
}

#[cfg(test)]
mod tests;
