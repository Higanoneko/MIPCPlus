//! 互传接收后缀的状态与操作，供 CLI、GUI 和 TUI 共用。

use super::{PROC_SMART_SHARE, PatchOp, RESTART_HINT, resolve_full_version_dir_or};
use crate::{
    install,
    patches::{PatchState, incoming_ext},
};
use anyhow::{Result, ensure};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum IncomingSupport {
    #[default]
    Hidden,
    Original,
    Applied,
    Partial,
    Incompatible,
    External,
    NeedsRecovery,
    Unreadable,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IncomingAction {
    Apply,
    Revert,
}

impl IncomingAction {
    pub fn label_key(self) -> &'static str {
        match self {
            Self::Apply => "btn.apply",
            Self::Revert => "btn.revert",
        }
    }

    pub fn operation_key(self) -> &'static str {
        match self {
            Self::Apply => "op.incoming.apply",
            Self::Revert => "op.incoming.revert",
        }
    }

    pub fn execute(self, dir: Option<PathBuf>, no_kill: bool) -> Result<Vec<String>> {
        match self {
            Self::Apply => apply_incoming_ext(dir, no_kill),
            Self::Revert => revert_incoming_ext(dir, no_kill),
        }
    }
}

impl IncomingSupport {
    pub(super) fn from_state(state: PatchState) -> Self {
        match state {
            PatchState::Missing => Self::Hidden,
            PatchState::Original => Self::Original,
            PatchState::Applied => Self::Applied,
            PatchState::Partial => Self::Partial,
            PatchState::Incompatible => Self::Incompatible,
            PatchState::External => Self::External,
            PatchState::NeedsRecovery => Self::NeedsRecovery,
        }
    }

    pub fn can_apply(self) -> bool {
        matches!(self, Self::Original | Self::Partial)
    }

    pub fn can_revert(self) -> bool {
        matches!(self, Self::Applied | Self::Partial)
    }

    pub fn actions(self) -> impl Iterator<Item = IncomingAction> {
        self.can_apply()
            .then_some(IncomingAction::Apply)
            .into_iter()
            .chain(self.can_revert().then_some(IncomingAction::Revert))
    }

    pub fn hint_key(self) -> &'static str {
        match self {
            Self::Original => "patch.incoming.hint.original",
            Self::Applied => "patch.incoming.hint.applied",
            Self::Partial => "patch.incoming.hint.partial",
            Self::Incompatible => "patch.incoming.hint.incompatible",
            Self::External => "patch.incoming.hint.external",
            Self::NeedsRecovery => "patch.incoming.hint.recovery",
            Self::Unreadable => "patch.incoming.hint.unreadable",
            Self::Hidden => "",
        }
    }
}

fn target(dir: Option<PathBuf>) -> Result<PathBuf> {
    let path = resolve_full_version_dir_or(dir)?;
    let is_component = path
        .file_name()
        .is_some_and(|n| n.eq_ignore_ascii_case(install::MISMART_SHARE_REL));
    let version = if is_component {
        path.parent().unwrap_or(&path)
    } else {
        &path
    };
    ensure!(
        install::is_manager_60(version),
        "互传接收后缀仅支持小米电脑管家 6.0，请指定版本目录或其 MiSmartShare 子目录"
    );
    let component = if is_component {
        path
    } else {
        install::component_dir(&path)
    };
    ensure!(
        component.is_dir(),
        "组件目录不存在：{}",
        component.display()
    );
    Ok(component)
}

pub(super) fn describe_incoming(status: &incoming_ext::Status) -> Vec<String> {
    let mut summary = format!("  互传接收后缀：{}", status.state.label());
    if status.total > 0 {
        summary.push_str(&format!(
            "（{}/{} 项保持原名）",
            status.applied, status.total
        ));
    }
    let mut lines = vec![summary];
    if let Some(note) = &status.note {
        lines.push(format!("    {note}"));
    }
    lines
}

pub fn incoming_ext_status(dir: Option<PathBuf>) -> Result<Vec<String>> {
    let dir = target(dir)?;
    let status = incoming_ext::current_state(&dir)?;
    let mut lines = vec![format!("目标：{}", dir.display())];
    lines.extend(describe_incoming(&status));
    Ok(lines)
}

pub fn apply_incoming_ext(dir: Option<PathBuf>, no_kill: bool) -> Result<Vec<String>> {
    let dir = target(dir)?;
    PatchOp::new(PROC_SMART_SHARE, no_kill).execute(incoming_ext::plan_apply(&dir)?, |report| {
        Ok(incoming_log(&dir, *report, true))
    })
}

pub fn revert_incoming_ext(dir: Option<PathBuf>, no_kill: bool) -> Result<Vec<String>> {
    let dir = target(dir)?;
    PatchOp::new(PROC_SMART_SHARE, no_kill).execute(incoming_ext::plan_revert(&dir)?, |report| {
        Ok(incoming_log(&dir, *report, false))
    })
}

fn incoming_log(dir: &Path, report: incoming_ext::Report, apply: bool) -> Vec<String> {
    if report.changed == 0 {
        return vec![format!(
            "• 互传接收后缀已是目标状态，跳过写入：{}",
            dir.display()
        )];
    }
    let action = if apply { "已应用" } else { "已还原" };
    let effect = if apply {
        "接收的可执行文件和脚本会保留原扩展名，请确认来源后再打开。"
    } else {
        "互传将重新为受限制的文件名追加 .1。"
    };
    vec![
        format!("✓ 互传接收后缀{action}：{}", dir.display()),
        format!(
            "  改写 {} 个文件，跳过 {} 个文件",
            report.changed, report.unchanged
        ),
        effect.into(),
        RESTART_HINT.into(),
    ]
}
