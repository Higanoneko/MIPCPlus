//! 手机盘机型守卫定位与指令复核。

use crate::infra::{bytes, pe::PeImage};
use anyhow::{Context, Result, ensure};

pub const ANCHOR: &[u8] = b"[dist_file] current device unsupport distfile";
const SEARCH_WINDOW: usize = 512;
const GUARD_LEN: usize = 6;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Site {
    pub offset: usize,
    pub original: [u8; GUARD_LEN],
    patched: [u8; GUARD_LEN],
    pub applied: bool,
}

impl Site {
    pub fn range(&self) -> std::ops::Range<usize> {
        self.offset..self.offset + GUARD_LEN
    }

    pub fn apply(&self, data: &mut [u8]) {
        data[self.range()].copy_from_slice(&self.patched);
    }
}

fn read_i32(bytes: &[u8]) -> i64 {
    i32::from_le_bytes(bytes.try_into().expect("四字节位移")) as i64
}

fn guard_site(
    data: &[u8],
    pe: &PeImage<&[u8]>,
    text_offset: usize,
    q_rva: i64,
    target_rva: i64,
    applied: bool,
) -> Option<Site> {
    let target = u32::try_from(target_rva).ok()?;
    let target_offset = pe.rva_to_offset(target)?;
    if target_offset < 5 || data.get(target_offset - 5) != Some(&0xe9) {
        return None;
    }

    let (original, patched) = if applied {
        let mut original = [0u8; GUARD_LEN];
        original[0] = 0x0f;
        original[1] = 0x85;
        let disp = i32::try_from(target_rva - (q_rva + 6)).ok()?;
        original[2..].copy_from_slice(&disp.to_le_bytes());
        let patched = data
            .get(text_offset..text_offset + GUARD_LEN)?
            .try_into()
            .ok()?;
        (original, patched)
    } else {
        let original = data
            .get(text_offset..text_offset + GUARD_LEN)?
            .try_into()
            .ok()?;
        let mut patched = [0u8; GUARD_LEN];
        patched[0] = 0xe9;
        let disp = i32::try_from(target_rva - (q_rva + 5)).ok()?;
        patched[1..5].copy_from_slice(&disp.to_le_bytes());
        patched[5] = 0x90;
        (original, patched)
    };
    Some(Site {
        offset: text_offset,
        original,
        patched,
        applied,
    })
}

pub fn analyze(data: &[u8]) -> Result<Site> {
    let pe = PeImage::parse_ref(data).context("无法解析 MiSmartShareDLL.dll")?;
    let sections = pe.sections();
    let text_index = (0..sections.len())
        .find(|&i| pe.section_name(i) == Some(".text"))
        .context("DLL 中没有 .text 节")?;
    let text = sections[text_index];
    let text_offset = text.raw_pointer as usize;
    let text_size = text.raw_size as usize;
    ensure!(text_size >= 16, ".text 节过小");
    let code = data
        .get(text_offset..text_offset.checked_add(text_size).context(".text 节越界")?)
        .context(".text 节超出文件范围")?;

    let anchor_rvas: Vec<u32> = bytes::offsets(data, ANCHOR)
        .filter_map(|offset| pe.offset_to_rva(offset))
        .collect();
    ensure!(
        !anchor_rvas.is_empty(),
        "未找到手机盘机型日志字符串（可能版本差异过大）"
    );

    let text_base = text.virtual_address as i64;
    let mut xrefs = Vec::new();
    for p in 0..=code.len() - 7 {
        if !matches!(code[p], 0x48..=0x4d)
            || code[p + 1] != 0x8d
            || !matches!(
                code[p + 2],
                0x05 | 0x0d | 0x15 | 0x1d | 0x25 | 0x2d | 0x35 | 0x3d
            )
        {
            continue;
        }
        let target = text_base + p as i64 + 7 + read_i32(&code[p + 3..p + 7]);
        if anchor_rvas.iter().any(|&rva| i64::from(rva) == target) {
            xrefs.push(p);
        }
    }
    ensure!(
        xrefs.len() == 1,
        "日志字符串的引用数={}（期望 1），版本结构变化，放弃",
        xrefs.len()
    );

    let xref_offset = xrefs[0];
    let xref_rva = text_base + xref_offset as i64;
    let mut original = Vec::new();
    let mut patched = Vec::new();
    for q in xref_offset.saturating_sub(SEARCH_WINDOW)..xref_offset {
        if q + GUARD_LEN > code.len() {
            continue;
        }
        let q_rva = text_base + q as i64;
        if code[q] == 0x0f && code[q + 1] == 0x85 {
            let target_rva = q_rva + 6 + read_i32(&code[q + 2..q + 6]);
            if target_rva > xref_rva
                && let Some(site) = guard_site(data, &pe, text_offset + q, q_rva, target_rva, false)
            {
                original.push(site);
            }
        } else if code[q] == 0xe9 && code[q + 5] == 0x90 {
            let target_rva = q_rva + 5 + read_i32(&code[q + 1..q + 5]);
            if target_rva > xref_rva
                && let Some(site) = guard_site(data, &pe, text_offset + q, q_rva, target_rva, true)
            {
                patched.push(site);
            }
        }
    }
    ensure!(
        original.len() + patched.len() == 1,
        "手机盘机型守卫候选不唯一（未处理 {}，已处理 {}），版本结构变化，放弃",
        original.len(),
        patched.len()
    );
    Ok(original.pop().or_else(|| patched.pop()).expect("唯一候选"))
}
