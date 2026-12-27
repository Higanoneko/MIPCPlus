//! 手机盘和互传后缀共用 MiSmartShareDLL.dll 及其首次备份。
//! 两个功能各自判断布局是否兼容，校验备份时一起核对所有已知改动。

pub(super) mod guard;
pub(super) mod table;

use crate::{infra::bytes, install::FileSnapshot, patches::PatchState};
use anyhow::{Context, Result, ensure};
use guard::Site;
use std::path::Path;
use table::{DOT, Entry, Kind};

pub(crate) struct ShareFile {
    pub(super) phone: Result<Site>,
    pub(super) wide: TableFile,
}

impl ShareFile {
    pub(crate) fn read(path: &Path) -> Result<Self> {
        let snapshot = FileSnapshot::read(path)?;
        let phone = guard::analyze(snapshot.bytes());
        let wide = TableFile::inspect(snapshot, Kind::Wide, phone.as_ref().ok());
        Ok(Self { phone, wide })
    }
}

pub(super) struct TableFile {
    pub snapshot: FileSnapshot,
    pub kind: Kind,
    pub entries: Result<Vec<Entry>>,
    pub backup: Result<()>,
}

impl TableFile {
    pub fn read_drop(dir: &Path) -> Result<Self> {
        let snapshot = FileSnapshot::read(&dir.join(table::DROP_DLL))?;
        Ok(Self::inspect(snapshot, Kind::Ansi, None))
    }

    fn inspect(snapshot: FileSnapshot, kind: Kind, phone: Option<&Site>) -> Self {
        let entries = table::collect(snapshot.bytes(), kind)
            .with_context(|| format!("{} 扩展名表分析失败", kind.file()));
        let known = entries.as_deref().unwrap_or_default();
        let backup = check_backup(&snapshot, phone, known)
            .with_context(|| format!("{} 原始备份校验失败", kind.file()));
        Self {
            snapshot,
            kind,
            entries,
            backup,
        }
    }

    pub fn backup_problem(&self) -> Option<(PatchState, String)> {
        let error = self.backup.as_ref().err()?;
        let state = if self.snapshot.backup().is_none() {
            PatchState::NeedsRecovery
        } else {
            PatchState::External
        };
        Some((state, format!("{error:#}")))
    }
}

fn check_backup(snapshot: &FileSnapshot, phone: Option<&Site>, entries: &[Entry]) -> Result<()> {
    let phone = phone.filter(|site| site.applied);
    let mut offsets: Vec<_> = entries
        .iter()
        .filter(|entry| entry.applied)
        .map(|entry| entry.offset)
        .collect();
    if phone.is_none() && offsets.is_empty() {
        ensure!(!snapshot.has_distinct_backup(), "当前文件与原始备份不匹配");
        return Ok(());
    }

    let original = snapshot.original()?;
    ensure!(
        offsets
            .iter()
            .all(|&offset| original.get(offset) == Some(&DOT)),
        "备份中的扩展名表不是原始状态"
    );
    if let Some(site) = phone {
        let range = site.range();
        ensure!(
            original.get(range.clone()) == Some(&site.original[..]),
            "备份中的手机盘守卫不是原始状态"
        );
        offsets.extend(range);
    }
    // 表项的逻辑顺序和它们在文件中的排列不同。重复偏移也会被 equal_except 拒绝。
    offsets.sort_unstable();
    ensure!(
        bytes::equal_except(original, snapshot.bytes(), &offsets),
        "组件已被外部修改或升级，备份与当前文件不匹配"
    );
    Ok(())
}
