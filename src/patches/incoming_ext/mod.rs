//! 互传接收后缀独立于控制中心，两个通道共用一次文件事务。
//! 6.0.2.47 的 Lyra 通道有 21 项宽字符扩展名，HTTP 通道有 22 项 ANSI 扩展名。

pub use super::smart_share::table::{DROP_DLL, SHARE_DLL};
use super::{
    PatchOutcome, PatchState,
    smart_share::{
        ShareFile, TableFile,
        table::{BANG, collect},
    },
};
use crate::install::{FileChange, FilePlan};
use anyhow::{Context, Result, ensure};
use std::path::Path;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Status {
    pub state: PatchState,
    pub applied: usize,
    pub total: usize,
    pub note: Option<String>,
}

impl Status {
    fn unavailable(state: PatchState, note: String) -> Self {
        Self {
            state,
            applied: 0,
            total: 0,
            note: Some(note),
        }
    }
}

pub fn current_state(dir: &Path) -> Result<Status> {
    if !dir.join(SHARE_DLL).try_exists()? {
        return Ok(Status::unavailable(
            PatchState::Missing,
            format!("组件目录缺少 {SHARE_DLL}"),
        ));
    }
    status_from_share(dir, &ShareFile::read(&dir.join(SHARE_DLL))?)
}

pub(crate) fn status_from_share(dir: &Path, share: &ShareFile) -> Result<Status> {
    if !dir.join(DROP_DLL).try_exists()? {
        return Ok(Status::unavailable(
            PatchState::Missing,
            format!("组件目录缺少 {DROP_DLL}"),
        ));
    }
    let drop = TableFile::read_drop(dir)?;
    let mut applied = 0;
    let mut total = 0;
    for file in [&share.wide, &drop] {
        let entries = match &file.entries {
            Ok(entries) => entries,
            Err(error) => {
                return Ok(Status::unavailable(
                    PatchState::Incompatible,
                    format!("{error:#}"),
                ));
            }
        };
        if let Some((state, note)) = file.backup_problem() {
            return Ok(Status::unavailable(state, note));
        }
        total += entries.len();
        applied += entries.iter().filter(|entry| entry.applied).count();
    }
    let state = if applied == 0 {
        PatchState::Original
    } else if applied == total {
        PatchState::Applied
    } else {
        PatchState::Partial
    };
    Ok(Status {
        state,
        applied,
        total,
        note: None,
    })
}

/// 两个文件都进入提交前的快照复核。还原时只从备份取回本功能修改的字节。
fn edit(file: TableFile, apply: bool) -> Result<FileChange> {
    let entries = file.entries?;
    file.backup?;
    let mut change = file.snapshot.edit();
    if apply {
        for entry in &entries {
            change.after[entry.offset] = BANG;
        }
    } else {
        let original = change.before.original()?;
        for entry in &entries {
            change.after[entry.offset] = original[entry.offset];
        }
    }
    if change.before.bytes() != change.after {
        let verified = collect(&change.after, file.kind).context("互传扩展名表写入后无法复核")?;
        ensure!(
            verified.len() == entries.len()
                && verified
                    .iter()
                    .zip(&entries)
                    .all(|(new, old)| new.offset == old.offset && new.applied == apply),
            "{} 扩展名表写入后位置或状态不一致，已中止",
            file.kind.file()
        );
    }
    Ok(change)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Report {
    pub changed: usize,
    pub unchanged: usize,
}

fn plan(dir: &Path, apply: bool) -> Result<FilePlan<Report>> {
    let share = ShareFile::read(&dir.join(SHARE_DLL))?;
    let drop = TableFile::read_drop(dir)?;
    let changes = [edit(share.wide, apply)?, edit(drop, apply)?];
    let changed = changes
        .iter()
        .filter(|c| c.before.bytes() != c.after)
        .count();
    let report = Report {
        changed,
        unchanged: changes.len() - changed,
    };
    Ok(FilePlan::new(changes, report))
}

pub(crate) fn plan_apply(dir: &Path) -> Result<FilePlan<Report>> {
    plan(dir, true)
}

pub(crate) fn plan_revert(dir: &Path) -> Result<FilePlan<Report>> {
    plan(dir, false)
}

pub fn apply(dir: &Path) -> Result<PatchOutcome> {
    Ok(if plan_apply(dir)?.commit()?.changed == 0 {
        PatchOutcome::AlreadyPatched
    } else {
        PatchOutcome::Patched
    })
}

pub fn revert(dir: &Path) -> Result<()> {
    plan_revert(dir)?.commit().map(|_| ())
}

#[cfg(test)]
pub(super) mod tests;
