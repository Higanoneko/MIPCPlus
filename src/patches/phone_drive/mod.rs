//! 6.0 手机盘（电脑访问手机）的运行时机型守卫。
//!
//! `MiSmartShareDLL.dll` 的 `DistFileBusinessMgr::Init` 在检查机型白名单后，用一条
//! 条件跳转决定是否进入支持路径。这里只把该跳转改成无条件跳转，不改机型、名单或驱动。
//! 定位以日志字符串为锚点，必须唯一命中预期指令形态，否则一律放弃。

use super::smart_share::{ShareFile, guard::analyze, table::SHARE_DLL};
use crate::{
    install::{FileChange, FilePlan},
    patches::{PatchOutcome, PatchState},
};
use anyhow::{Context, Result, bail, ensure};
use std::path::Path;

pub const TARGET_DLL: &str = SHARE_DLL;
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
    Ok(status_from_share(&ShareFile::read(path)?))
}

pub(crate) fn status_from_share(share: &ShareFile) -> Status {
    let (state, note) = match &share.phone {
        Err(error) => (PatchState::Incompatible, Some(format!("{error:#}"))),
        Ok(site) => match share.wide.backup_problem() {
            Some((state, reason)) => (state, Some(reason)),
            None if site.applied => (PatchState::Applied, None),
            None => (PatchState::Original, None),
        },
    };
    Status { state, note }
}

pub(crate) fn prepare_selected(path: &Path, apply: bool) -> Result<Preparation> {
    let share = ShareFile::read(path)?;
    let site = match share.phone {
        Ok(site) => site,
        Err(error) => return Ok(Preparation::Incompatible(format!("{error:#}"))),
    };
    share.wide.backup?;
    if site.applied == apply {
        return Ok(Preparation::Unchanged);
    }

    let mut change = share.wide.snapshot.edit();
    if apply {
        site.apply(&mut change.after);
    } else {
        let original = change.before.original()?;
        change.after[site.range()].copy_from_slice(&original[site.range()]);
    }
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
