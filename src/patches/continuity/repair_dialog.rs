//! 管家启动时可能在延迟服务就绪前显示提示。保留确认和取消回调，只取消服务修复的自动确认。
use super::Action;
use crate::{
    infra::bytes::{find_bytes, read_js_ident, unique_offset},
    install::{self, FilePlan, FileSnapshot},
};
use anyhow::{Context, Result, ensure};
use std::path::Path;

const CASE: &[u8] = br#"case"deviceServiceDependencyCheck":"#;
const COUNT: &[u8] = br#"("checkUpdate"==="#;
const SERVICE: &[u8] = br#"||"deviceServiceDependencyCheck"==="#;
const MARK_PREFIX: &[u8] = b"/*MIPCPlus:repair-ui:";
const MARK: &[u8] = b"/*MIPCPlus:repair-ui:1*/";

// 两种提示共用同一个 effect。切换时按“有无倒计时”重新调度，并让已排队的旧回调
// 在秒数归零时只清理定时器，避免替刚出现的服务提示按下确认。
const TICK: &[u8] = b"if(!t||!g||l.current<=0)return;const e=window.setInterval((()=>{const t=l.current;if(t<=1)return window.clearInterval(e),s(0),";
const AUTO: &[u8] =
    b"void m();s(t-1)}),1e3);return()=>window.clearInterval(e)}),[m,g,t]);return{TipDialog:";
const MANUAL: &[u8] = b"t>0&&m();s(t-1)}),1e3);return()=>window.clearInterval(e)}),[m,g,t,l.current>0]);return{TipDialog:";

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Mode {
    Unrelated,
    Unsupported,
    Automatic,
    Manual,
}

impl Mode {
    pub(super) fn label(self) -> Option<&'static str> {
        match self {
            Self::Unrelated => None,
            Self::Unsupported => Some("管家服务修复：未识别倒计时结构，已跳过。"),
            Self::Automatic => Some("管家服务修复：9 秒后自动确认。"),
            Self::Manual => Some("管家服务修复：仅手动确认。"),
        }
    }
}

/// 从原始分支生成两个可逐字节比对的局部片段。其它补丁可以改变片段之外的长度和内容。
fn variants(source: &[u8]) -> Result<Option<(&[u8], Vec<u8>)>> {
    let Some(case) = unique_offset(source, CASE)? else {
        return Ok(None);
    };
    let data = &source[case..];
    let (Some(count), Some(tick)) = (unique_offset(data, COUNT)?, unique_offset(data, TICK)?)
    else {
        return Ok(None);
    };
    let body = &data[CASE.len()..count];
    let (Some(fix), Some(ignore)) = (
        unique_offset(body, br#"("fix_smart_share_service")"#)?,
        unique_offset(body, br#"("ignore_smart_share_service")"#)?,
    ) else {
        return Ok(None);
    };
    if fix >= ignore
        || find_bytes(&body[..fix], b"onOK:").is_none()
        || find_bytes(&body[fix..ignore], b"onCancel:").is_none()
        || find_bytes(body, br#"case""#).is_some()
    {
        return Ok(None);
    }
    let arg = count + COUNT.len();
    let Some((name, len)) = read_js_ident(&data[arg..]) else {
        return Ok(None);
    };
    let start = arg + len;
    let Some(rest) = data[start..]
        .strip_prefix(SERVICE)
        .and_then(|rest| rest.strip_prefix(name))
    else {
        return Ok(None);
    };
    let end = data.len() - rest.len();
    let timer = tick + TICK.len();
    if !rest.starts_with(b"?9:0)") || end >= tick || !data[timer..].starts_with(AUTO) {
        return Ok(None);
    }
    let original = &data[..timer + AUTO.len()];
    let manual = [&data[..start], MARK, &data[end..timer], MANUAL].concat();
    Ok(Some((original, manual)))
}

/// None 表示只读查询。仅对可识别的完整版管家 6.0 应用，独立互联继续走服务事务。
pub(super) fn plan(root: &Path, action: Option<Action>) -> Result<FilePlan<Mode>> {
    let Some(version) = install::manager_version_dir(root)
        .ok()
        .filter(|dir| install::is_manager_60(dir) && dir.join("XiaomiPCManager.dll").is_file())
    else {
        return Ok(FilePlan::new([], Mode::Unrelated));
    };
    let Some(path) = install::manager_web_script(&version) else {
        return Ok(FilePlan::new([], Mode::Unsupported));
    };
    let file = FileSnapshot::read(&path)?;
    let marked = unique_offset(file.bytes(), MARK_PREFIX)?.is_some();
    if !marked && matches!(action, Some(Action::Revert)) {
        return Ok(FilePlan::new([], Mode::Unrelated));
    }
    let source = if marked {
        file.original()?
    } else {
        file.bytes()
    };
    let Some((original, manual)) = variants(source)? else {
        ensure!(!marked, "无法从 main.js 备份还原服务修复提示");
        return Ok(FilePlan::new([], Mode::Unsupported));
    };
    if let Some(backup) = file.backup() {
        ensure!(
            find_bytes(backup, MARK_PREFIX).is_none()
                && unique_offset(backup, CASE)?.is_some_and(|i| backup[i..].starts_with(original)),
            "main.js 备份与服务修复提示不匹配"
        );
    }
    let at = unique_offset(file.bytes(), CASE)?.context("main.js 缺少服务修复提示")?;
    let (current, replacement, mode) = if marked {
        (manual.as_slice(), original, Mode::Manual)
    } else {
        (original, manual.as_slice(), Mode::Automatic)
    };
    ensure!(
        file.bytes()[at..].starts_with(current),
        "main.js 的服务修复提示已被修改，已停止操作"
    );
    let target = match action {
        Some(Action::Apply { .. }) => Mode::Manual,
        Some(Action::Revert) => Mode::Automatic,
        None => mode,
    };
    if mode == target {
        return Ok(FilePlan::new([], mode));
    }
    let range = at..at + current.len();
    let replacement = replacement.to_vec();
    let mut edit = file.edit();
    edit.after.splice(range, replacement);
    Ok(FilePlan::new([edit], target))
}
