//! 互传接收扩展名表的定位和校验。

use crate::infra::bytes;
use anyhow::{Context, Result, bail, ensure};

pub const SHARE_DLL: &str = "MiSmartShareDLL.dll";
pub const DROP_DLL: &str = "MiDropTransfer.dll";

/// 两份表的内容一致；宽字符表可能缺 `.m`，缺项跳过。
pub const EXTS: [&str; 22] = [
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
pub const WIDE_BEFORE: usize = 0x100;
const WIDE_AFTER: usize = 0x600;

/// 低于该数量认定为目标已变，放弃修改而不是部分处理。
const MIN_ENTRIES: usize = 15;

pub const DOT: u8 = b'.';
pub const BANG: u8 = b'!';

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Wide,
    Ansi,
}

impl Kind {
    pub fn file(self) -> &'static str {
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
pub struct Entry {
    pub offset: usize,
    pub applied: bool,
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

pub fn collect(data: &[u8], kind: Kind) -> Result<Vec<Entry>> {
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
