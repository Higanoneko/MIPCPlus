//! 互传接收扩展名表的定位和校验。

use crate::infra::bytes;
use anyhow::{Context, Result, ensure};

pub const SHARE_DLL: &str = "MiSmartShareDLL.dll";
pub const DROP_DLL: &str = "MiDropTransfer.dll";

/// 两份表的内容一致；宽字符表可能缺 `.m`，缺项跳过。
pub const EXTS: [&str; 22] = [
    ".lnk", ".m", ".msp", ".msc", ".sct", ".pif", ".wsf", ".vbe", ".exe", ".wsh", ".bat", ".com",
    ".hta", ".dll", ".scr", ".vbs", ".reg", ".cmd", ".msi", ".js", ".ps", ".ps1",
];

// 表头四项的间距固定，允许各自处于应用前或应用后的状态。
const ANSI_HEAD: &[u8] = b".lnk\0\0\0\0.m\0\0.msp\0\0\0\0.msc\0";
const ANSI_PREFIXES: &[usize] = &[0, 8, 12, 20];
const ANSI_WINDOW: usize = 0x120;

// 实际的宽字符表有多项位于 .lnk 之前，文件中还可能包含无关的 *.lnk。
pub const WIDE_BEFORE: usize = 0x100;
const WIDE_AFTER: usize = 0x600;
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

    fn pattern(self, ext: &str) -> Vec<u8> {
        match self {
            Self::Wide => bytes::utf16z(ext),
            Self::Ansi => [ext.as_bytes(), &[0]].concat(),
        }
    }

    fn window(self, data: &[u8], start: usize) -> Option<std::ops::Range<usize>> {
        match self {
            Self::Ansi => {
                let head = data.get(start..start + ANSI_HEAD.len())?;
                let valid = ANSI_PREFIXES.iter().all(|&i| matches!(head[i], DOT | BANG))
                    && bytes::equal_except(head, ANSI_HEAD, ANSI_PREFIXES);
                valid.then_some(start..(start + ANSI_WINDOW).min(data.len()))
            }
            Self::Wide => {
                Some(start.saturating_sub(WIDE_BEFORE)..(start + WIDE_AFTER).min(data.len()))
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub offset: usize,
    pub applied: bool,
}

// 仅接受完整的 NUL 结尾字符串，排除文件名或通配符中的同名后缀。
fn matches_item(data: &[u8], offset: usize, kind: Kind) -> bool {
    let width = if kind == Kind::Wide { 2 } else { 1 };
    offset.is_multiple_of(width)
        && (offset == 0 || data[offset - width..offset].iter().all(|&b| b == 0))
}

fn scan_window(data: &[u8], kind: Kind, range: std::ops::Range<usize>) -> Result<Vec<Entry>> {
    let scope = &data[range.clone()];
    let mut entries = Vec::new();
    for ext in EXTS {
        let mut pattern = kind.pattern(ext);
        let mut entry = None;
        for lead in [DOT, BANG] {
            pattern[0] = lead;
            for position in bytes::offsets(scope, &pattern) {
                let offset = range.start + position;
                if offset != range.start && !matches_item(data, offset, kind) {
                    continue;
                }
                ensure!(entry.is_none(), "{ext} 的扩展名表项命中多处，已中止");
                entry = Some(Entry {
                    offset,
                    applied: lead == BANG,
                });
            }
        }
        entries.extend(entry);
    }
    Ok(entries)
}

pub fn collect(data: &[u8], kind: Kind) -> Result<Vec<Entry>> {
    let mut table = None;
    let mut head = kind.pattern(".lnk");
    for lead in [DOT, BANG] {
        head[0] = lead;
        for start in bytes::offsets(data, &head) {
            if kind == Kind::Wide && !matches_item(data, start, kind) {
                continue;
            }
            let Some(range) = kind.window(data, start) else {
                continue;
            };
            let entries = scan_window(data, kind, range)?;
            if entries.len() >= MIN_ENTRIES {
                ensure!(table.is_none(), "存在多张候选扩展名表，已中止");
                table = Some(entries);
            }
        }
    }
    table.context("未找到至少包含 15 项的互传扩展名表")
}
