//! 互传接收文件的扩展名拦截。
//!
//! 互传在落盘前会检查文件名扩展名，命中黑名单时把 `a.exe` 存成 `a.exe.1`。
//! 两份黑名单：
//!
//! - `MiSmartShareDLL.dll`（宽字符，Lyra 互传主通道，`RenameDownloadFile`）共 21 项，缺 `.m`；
//! - `MiDropTransfer.dll`（ANSI，HTTP 下载路径）共 22 项。
//!
//! 这里只把每项首字符 `.` 改成 `!`，比较永远不命中；`.1` 字面量与判定流程都不动。
//! 因为改动是自反的单字节切换，缺少 `.orig.bak` 时可以直接从当前文件重建原始表。

use crate::{
    infra::bytes,
    install::{self, FileChange, FilePlan, FileSnapshot},
    patches::PatchState,
};
use anyhow::{Context, Result, bail, ensure};
use std::path::{Path, PathBuf};

pub const SHARE_DLL: &str = "MiSmartShareDLL.dll";
pub const DROP_DLL: &str = "MiDropTransfer.dll";
pub const FEATURE_KEY: &str = "IncomingExtension";

/// 两份表的内容一致；宽字符表可能缺 `.m`，缺项跳过。
const EXTS: [&str; 22] = [
    ".lnk", ".m", ".msp", ".msc", ".sct", ".pif", ".wsf", ".vbe", ".exe", ".wsh", ".bat", ".com",
    ".hta", ".dll", ".scr", ".vbs", ".reg", ".cmd", ".msi", ".js", ".ps", ".ps1",
];

/// ANSI 表头：`.lnk` / `.m` / `.msp` / `.msc` 的 8 字节对齐排布。
const ANSI_HEAD: &[u8] = b".lnk\0\0\0\0.m\0\0.msp\0\0\0\0.msc";
const ANSI_BANG_HEAD: &[u8] = b"!lnk\0\0\0\0!m\0\0!msp\0\0\0\0!msc";
const ANSI_WINDOW: usize = 0x120;

/// 宽字符表头：`".lnk\0"`，表项可能排在表头之前，因此窗口向前留出余量。
const WIDE_HEAD: &[u8] = b".\0l\0n\0k\0\0\0";
const WIDE_BANG_HEAD: &[u8] = b"!\0l\0n\0k\0\0\0";
const WIDE_BEFORE: usize = 0x100;
const WIDE_AFTER: usize = 0x600;

/// 低于该数量认定为目标已变，放弃修改而不是部分处理。
const MIN_ENTRIES: usize = 15;

const DOT: u8 = b'.';
const BANG: u8 = b'!';

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Wide,
    Ansi,
}

impl Kind {
    fn file(self) -> &'static str {
        match self {
            Self::Wide => SHARE_DLL,
            Self::Ansi => DROP_DLL,
        }
    }

    /// 单个表项的字节形态：首字符 `.` / `!`，其后是剩余字母，再补字符串结尾。
    fn pattern(self, ext: &str, patched: bool) -> Vec<u8> {
        let mut text = String::with_capacity(ext.len());
        text.push(if patched { '!' } else { '.' });
        text.push_str(&ext[1..]);
        match self {
            // 宽字符项以双字节 NUL 结尾。
            Self::Wide => bytes::utf16z(&text),
            Self::Ansi => {
                let mut out = text.into_bytes();
                out.push(0);
                out
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Entry {
    offset: usize,
    applied: bool,
}

/// 表在文件中的搜索窗口，已裁剪到数据范围内。
fn window(data: &[u8], kind: Kind) -> Result<(usize, usize)> {
    match kind {
        Kind::Ansi => {
            let heads: Vec<usize> = bytes::offsets(data, ANSI_HEAD)
                .chain(bytes::offsets(data, ANSI_BANG_HEAD))
                .collect();
            ensure!(
                heads.len() == 1,
                "ANSI 扩展名表特征命中 {} 处（期望 1），版本结构变化，放弃",
                heads.len()
            );
            let start = heads[0];
            Ok((start, (start + ANSI_WINDOW).min(data.len())))
        }
        Kind::Wide => {
            let heads: Vec<usize> = bytes::offsets(data, WIDE_HEAD)
                .chain(bytes::offsets(data, WIDE_BANG_HEAD))
                .collect();
            ensure!(
                !heads.is_empty(),
                "未找到宽字符扩展名表特征（可能版本差异过大）"
            );
            let mut best: Option<(usize, usize)> = None;
            for start in heads {
                let from = start.saturating_sub(WIDE_BEFORE);
                let to = (start + WIDE_AFTER).min(data.len());
                let scope = &data[from..to];
                let count = EXTS
                    .iter()
                    .filter(|ext| {
                        bytes::find_bytes(scope, &kind.pattern(ext, false)).is_some()
                            || bytes::find_bytes(scope, &kind.pattern(ext, true)).is_some()
                    })
                    .count();
                if best.is_none_or(|(found, _)| count > found) {
                    best = Some((count, start));
                }
            }
            let (count, start) = best.context("加权定位失败")?;
            ensure!(
                count >= MIN_ENTRIES,
                "宽字符扩展名表仅命中 {} 项（期望 {}），版本结构变化，放弃",
                count,
                EXTS.len()
            );
            Ok((
                start.saturating_sub(WIDE_BEFORE),
                (start + WIDE_AFTER).min(data.len()),
            ))
        }
    }
}

fn collect(data: &[u8], kind: Kind) -> Result<Vec<Entry>> {
    let (from, to) = window(data, kind)?;
    let scope = &data[from..to];
    let mut entries = Vec::new();
    for ext in EXTS {
        let mut hits = Vec::new();
        for patched in [false, true] {
            let pattern = kind.pattern(ext, patched);
            for offset in bytes::offsets(scope, &pattern) {
                hits.push((from + offset, patched));
            }
        }
        match hits.as_slice() {
            [] => continue,
            [(offset, applied)] => entries.push(Entry {
                offset: *offset,
                applied: *applied,
            }),
            many => bail!("{ext} 的扩展名表项命中 {} 处，结构变化，已中止", many.len()),
        }
    }
    ensure!(
        entries.len() >= MIN_ENTRIES,
        "扩展名表项过少（{}），版本结构变化，放弃",
        entries.len()
    );
    Ok(entries)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Status {
    pub state: PatchState,
    pub applied: usize,
    pub total: usize,
    pub note: Option<String>,
}

struct Analysis {
    kind: Kind,
    path: PathBuf,
    snapshot: FileSnapshot,
    entries: Vec<Entry>,
}

fn analyze(path: &Path, kind: Kind) -> Result<Analysis> {
    let snapshot = FileSnapshot::read(path)?;
    let entries = collect(snapshot.bytes(), kind)
        .with_context(|| format!("{} 扩展名表分析失败", path.display()))?;
    Ok(Analysis {
        kind,
        path: path.to_owned(),
        snapshot,
        entries,
    })
}

/// 备份必须能解释整个当前文件：除已应用的表项首字节外完全一致。
fn check_backup(analysis: &Analysis) -> Result<()> {
    if !analysis.snapshot.has_distinct_backup() {
        return Ok(());
    }
    let original = analysis.snapshot.original()?;
    let differs: Vec<usize> = analysis
        .entries
        .iter()
        .filter(|entry| entry.applied)
        .map(|entry| entry.offset)
        .collect();
    ensure!(
        bytes::equal_except(original, analysis.snapshot.bytes(), &differs),
        "{} 已被外部修改或升级，备份与当前文件不匹配",
        analysis.path.display()
    );
    Ok(())
}

pub fn current_state(dir: &Path) -> Result<Status> {
    let mut applied = 0;
    let mut total = 0;
    let mut missing = Vec::new();
    let mut notes = Vec::new();
    let mut external = false;
    let mut without_backup = false;
    for kind in [Kind::Wide, Kind::Ansi] {
        let path = dir.join(kind.file());
        if !path.try_exists()? {
            missing.push(kind.file());
            continue;
        }
        let analysis = match analyze(&path, kind) {
            Ok(analysis) => analysis,
            Err(error) => {
                return Ok(Status {
                    state: PatchState::Incompatible,
                    applied,
                    total,
                    note: Some(format!("{error:#}")),
                });
            }
        };
        let count = analysis
            .entries
            .iter()
            .filter(|entry| entry.applied)
            .count();
        total += analysis.entries.len();
        applied += count;
        if count > 0 && analysis.snapshot.backup().is_none() {
            without_backup = true;
        }
        if let Err(error) = check_backup(&analysis) {
            external = true;
            notes.push(format!("{error:#}"));
        }
    }
    if !missing.is_empty() {
        return Ok(Status {
            state: PatchState::Missing,
            applied,
            total,
            note: Some(format!("组件目录缺少：{}", missing.join("、"))),
        });
    }
    let state = if external {
        PatchState::External
    } else if applied == 0 {
        PatchState::Original
    } else if applied < total {
        PatchState::Partial
    } else {
        PatchState::Applied
    };
    if without_backup && !external {
        notes.push("没有原始备份，首次操作会从当前文件重建".into());
    }
    Ok(Status {
        state,
        applied,
        total,
        note: notes.into_iter().next(),
    })
}

/// 只有明确不兼容的可选组件允许全选时跳过。文件或备份错误必须向上传递。
pub(crate) enum Preparation {
    Change(Vec<FileChange>),
    Unchanged,
    Incompatible(String),
}

/// 补丁是自反的字节切换：已打补丁但没有备份时，从当前文件翻回 `.` 重建原件。
fn adopt(analyses: &[Analysis]) -> Result<bool> {
    let mut wrote = false;
    for analysis in analyses {
        if analysis.snapshot.backup().is_some()
            || analysis.entries.iter().all(|entry| !entry.applied)
        {
            continue;
        }
        let mut original = analysis.snapshot.bytes().to_vec();
        for entry in analysis.entries.iter().filter(|entry| entry.applied) {
            original[entry.offset] = DOT;
        }
        ensure!(
            collect(&original, analysis.kind)?
                .iter()
                .all(|e| !e.applied),
            "无法从当前文件重建 {} 的原始表",
            analysis.path.display()
        );
        install::write_file_atomic(&install::backup_path(&analysis.path), &original)
            .with_context(|| format!("无法为 {} 建立原始备份", analysis.path.display()))?;
        wrote = true;
    }
    Ok(wrote)
}

pub(crate) fn prepare_selected(dir: &Path, apply: bool) -> Result<Preparation> {
    let mut analyses = Vec::new();
    for kind in [Kind::Wide, Kind::Ansi] {
        let path = dir.join(kind.file());
        if !path.try_exists()? {
            return Ok(Preparation::Incompatible(format!(
                "组件目录缺少 {}",
                kind.file()
            )));
        }
        analyses.push(analyze(&path, kind)?);
    }
    for analysis in &analyses {
        check_backup(analysis)?;
    }
    if adopt(&analyses)? {
        analyses.clear();
        for kind in [Kind::Wide, Kind::Ansi] {
            analyses.push(analyze(&dir.join(kind.file()), kind)?);
        }
    }

    let mut changes = Vec::new();
    for analysis in analyses {
        if analysis.entries.iter().all(|entry| entry.applied == apply) {
            continue;
        }
        let Analysis {
            kind,
            snapshot,
            entries,
            ..
        } = analysis;
        let mut change = snapshot.edit();
        for entry in &entries {
            if entry.applied != apply {
                change.after[entry.offset] = if apply { BANG } else { DOT };
            }
        }
        let verified = collect(&change.after, kind).context("互传扩展名表写入后无法复核")?;
        ensure!(
            verified.iter().all(|entry| entry.applied == apply),
            "互传扩展名表写入后状态不一致，已中止"
        );
        changes.push(change);
    }
    Ok(if changes.is_empty() {
        Preparation::Unchanged
    } else {
        Preparation::Change(changes)
    })
}

/// 一次操作写入了几个文件、有几个文件已经处于目标状态。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Report {
    pub changed: usize,
    pub unchanged: usize,
}

pub(crate) fn plan_apply(dir: &Path) -> Result<FilePlan<Report>> {
    plan(dir, true)
}

pub(crate) fn plan_revert(dir: &Path) -> Result<FilePlan<Report>> {
    plan(dir, false)
}

fn plan(dir: &Path, apply: bool) -> Result<FilePlan<Report>> {
    match prepare_selected(dir, apply)? {
        Preparation::Change(changes) => {
            let changed = changes.len();
            Ok(FilePlan::new(
                changes,
                Report {
                    changed,
                    unchanged: 0,
                },
            ))
        }
        Preparation::Unchanged => Ok(FilePlan::new(
            Vec::<FileChange>::new(),
            Report {
                changed: 0,
                unchanged: 2,
            },
        )),
        Preparation::Incompatible(reason) => bail!("{reason}"),
    }
}

#[cfg(test)]
mod tests;
