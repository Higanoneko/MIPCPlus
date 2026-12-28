use super::*;
use crate::install::{MANAGER_SCRIPT_REL, backup_path};
use std::{fs, path::PathBuf, process::Command};

const DIALOG: &str = concat!(
    r#"function show(kind){switch(kind){case"deviceServiceDependencyCheck":"#,
    r#"dialog({onOK:()=>call("fix_smart_share_service"),onCancel:()=>call("ignore_smart_share_service")})}"#,
    r#"count("checkUpdate"===kind||"deviceServiceDependencyCheck"===kind?9:0),visible=true}"#,
    "function tip(){effect((()=>{if(!t||!g||l.current<=0)return;",
    "const e=window.setInterval((()=>{const t=l.current;if(t<=1)return window.clearInterval(e),",
    "s(0),void m();s(t-1)}),1e3);return()=>window.clearInterval(e)}),[m,g,t]);return{TipDialog:dialog}}"
);

fn manager_script(root: &Path, source: &str) -> PathBuf {
    let version = root.join("6.0.2.47");
    let script = version.join(MANAGER_SCRIPT_REL);
    fs::create_dir_all(script.parent().unwrap()).unwrap();
    fs::write(version.join("XiaomiPCManager.dll"), []).unwrap();
    fs::write(&script, source).unwrap();
    script
}

#[test]
fn reapply_to_four_delayed_services_disables_only_the_manager_repair_countdown() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let host = Fake::new();
    let template = host.services.borrow()[CORE_SERVICE].clone();
    for member in [Member::Distributed, Member::Handoff] {
        host.services
            .borrow_mut()
            .insert(member.name(), template.clone());
    }
    // 从旧版已启用延迟启动和登录检查的机器升级。已有其它设置页补丁共用首次备份。
    run(&host, root, APPLY, true).unwrap();
    host.events.take();
    let before = host.live();
    let writes = host.writes.get();
    let script = manager_script(root, &format!("/*hotkeys*/{DIALOG}"));
    let backup = backup_path(&script);
    fs::write(&backup, DIALOG).unwrap();
    run(&host, root, APPLY, false).unwrap();
    let manual = fs::read_to_string(&script).unwrap();
    assert!(!manual.contains(r#"||"deviceServiceDependencyCheck"===kind"#));
    assert!(manual.contains(r#"count("checkUpdate"===kind"#));
    assert!(manual.contains("s(0),t>0&&m()"));
    assert!(manual.contains("[m,g,t,l.current>0]"));
    assert!(manual.contains(r#"onOK:()=>call("fix_smart_share_service")"#));
    assert!(manual.contains(r#"onCancel:()=>call("ignore_smart_share_service")"#));
    assert!(
        status(&host, root)
            .unwrap()
            .lines
            .join("\n")
            .contains("仅手动")
    );
    run(&host, root, APPLY, true).unwrap();
    assert_eq!(fs::read_to_string(&script).unwrap(), manual);
    assert_eq!(host.live(), before);
    assert!(before.services.values().all(|s| s.config.delayed));
    assert_eq!(host.writes.get(), writes);
    assert!(host.events.take().is_empty());

    fs::write(&script, format!("{manual}/*settings*/")).unwrap();
    run(&host, root, Action::Revert, false).unwrap();
    assert_eq!(
        fs::read_to_string(&script).unwrap(),
        format!("/*hotkeys*/{DIALOG}/*settings*/")
    );
    assert_eq!(fs::read_to_string(backup).unwrap(), DIALOG);
}

#[test]
fn manager_countdown_rolls_back_with_service_and_task_failures() {
    let tmp = tempfile::tempdir().unwrap();
    let host = Fake::new();
    let script = manager_script(tmp.path(), DIALOG);
    let original = host.live();
    host.fail_writes.set(&[2]);
    assert!(run(&host, tmp.path(), APPLY, false).is_err());
    assert_eq!(fs::read_to_string(&script).unwrap(), DIALOG);
    assert_eq!(host.live(), original);
    host.fail_writes.set(&[]);
    host.fail_task.set(true);
    assert!(run(&host, tmp.path(), APPLY, false).is_err());
    assert_eq!(fs::read_to_string(&script).unwrap(), DIALOG);
    host.fail_task.set(false);
    run(&host, tmp.path(), APPLY, false).unwrap();
    let applied = fs::read_to_string(&script).unwrap();
    assert_ne!(applied, DIALOG);
    host.fail_task.set(true);
    assert!(run(&host, tmp.path(), Action::Revert, false).is_err());
    assert_eq!(fs::read_to_string(&script).unwrap(), applied);
    host.fail_task.set(false);
    run(&host, tmp.path(), Action::Revert, false).unwrap();
    assert_eq!(fs::read_to_string(script).unwrap(), DIALOG);
}

#[test]
fn script_only_patch_is_reversible_without_a_service_record() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let host = Fake::new();
    for member in [Member::Core, Member::Dist] {
        let mut services = host.services.borrow_mut();
        let service = services.get_mut(member.name()).unwrap();
        service.config = plan::target(member, &service.config, true);
    }
    let script = manager_script(root, DIALOG);
    let nested = root.join("6.0.2.47/MiSmartShare").join(MANAGER_SCRIPT_REL);
    fs::create_dir_all(nested.parent().unwrap()).unwrap();
    fs::rename(script, &nested).unwrap();
    let initial = status(&host, root).unwrap();
    assert!(initial.lines.join("\n").contains("9 秒后自动确认"));
    assert!(!backup_path(&nested).exists());
    run(&host, root, Action::Apply { guard: false }, true).unwrap();
    assert_ne!(fs::read_to_string(&nested).unwrap(), DIALOG);
    assert!(state::read(root, &host.live()).unwrap().is_none());
    host.services.borrow_mut().clear();
    assert!(status(&host, root).unwrap().available);
    run(&host, root, Action::Revert, true).unwrap();
    run(&host, root, Action::Revert, true).unwrap();
    assert_eq!(fs::read_to_string(nested).unwrap(), DIALOG);
    assert!(!status(&host, root).unwrap().available);
    assert!(host.events.take().is_empty());
}

#[test]
fn standalone_and_unrecognized_dialogs_only_configure_services() {
    for source in [
        DIALOG.to_owned(),
        DIALOG.replace("===kind?9:0", "===other?9:0"),
        DIALOG.replace("fix_smart_share_service", "fix_another_service"),
        DIALOG.replace("ignore_smart_share_service", "ignore_another_service"),
        DIALOG.replace("onOK:", "onOther:"),
        DIALOG.replace("onCancel:", "onOther:"),
        DIALOG.replace("void m()", "void other()"),
    ] {
        let tmp = tempfile::tempdir().unwrap();
        let host = Fake::new();
        let script = manager_script(tmp.path(), &source);
        if source == DIALOG {
            fs::remove_file(tmp.path().join("6.0.2.47/XiaomiPCManager.dll")).unwrap();
        }
        run(&host, tmp.path(), APPLY, false).unwrap();
        assert!(host.live().services.values().all(|s| s.config.delayed));
        run(&host, tmp.path(), Action::Revert, false).unwrap();
        assert_eq!(fs::read_to_string(&script).unwrap(), source);
        assert!(!backup_path(&script).exists());
    }
}

#[test]
fn ambiguous_or_damaged_dialog_never_overwrites_the_file_or_services() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let host = Fake::new();
    let script = manager_script(root, &DIALOG.repeat(2));
    let backup = backup_path(&script);
    assert!(run(&host, root, APPLY, true).is_err());
    assert!(!backup.exists());
    fs::write(&script, DIALOG).unwrap();
    fs::write(&backup, DIALOG.replace("kind", "other")).unwrap();
    assert!(run(&host, root, APPLY, true).is_err());
    assert_eq!(host.writes.get(), 0);
    fs::write(&backup, DIALOG).unwrap();
    run(&host, root, APPLY, false).unwrap();
    let writes = host.writes.get();
    let manual = fs::read_to_string(&script).unwrap();
    fs::remove_file(&backup).unwrap();
    for action in [APPLY, Action::Revert] {
        assert!(run(&host, root, action, true).is_err());
        assert!(!backup.exists());
    }
    for invalid in [&manual, "other version"] {
        fs::write(&backup, invalid).unwrap();
        assert!(run(&host, root, Action::Revert, true).is_err());
        assert_eq!(fs::read_to_string(&script).unwrap(), manual);
    }
    fs::write(&backup, DIALOG).unwrap();
    for damaged in [
        manual.replace("repair-ui:1", "repair-ui:2"),
        manual.replace("t>0&&m()", "m()"),
        manual.replace("onOK:", "onOther:"),
        format!("{manual}/*MIPCPlus:repair-ui:1*/"),
    ] {
        fs::write(&script, &damaged).unwrap();
        assert!(run(&host, root, Action::Revert, true).is_err());
        assert!(run(&host, root, APPLY, true).is_err());
        assert_eq!(fs::read_to_string(&script).unwrap(), damaged);
    }
    assert_eq!(host.writes.get(), writes);
    assert_eq!(host.guard.get(), Guard::Owned);
    fs::write(&script, manual).unwrap();
    run(&host, root, Action::Revert, false).unwrap();
    assert_eq!(fs::read_to_string(&script).unwrap(), DIALOG);
}

/// Node 仅执行合成提示和模拟时钟。分别重现修复前的自动确认和修复后的手动操作。
#[test]
#[ignore = "requires Node.js to run the synthetic repair dialog"]
fn synthetic_service_repair_waits_for_manual_confirmation() {
    let tmp = tempfile::tempdir().unwrap();
    let script = manager_script(tmp.path(), DIALOG);
    run(&Fake::new(), tmp.path(), APPLY, false).unwrap();
    let manual = fs::read_to_string(script).unwrap();
    let probe = tmp.path().join("probe.cjs");
    let harness = include_str!("../../../../tests/fixtures/RepairDialogProbe.cjs");
    for (source, mode) in [(DIALOG, "auto"), (manual.as_str(), "manual")] {
        fs::write(&probe, harness.replace("/*fixture*/", source)).unwrap();
        let test = Command::new("node")
            .env_remove("NODE_OPTIONS")
            .arg(&probe)
            .arg(mode)
            .output()
            .unwrap();
        assert!(
            test.status.success(),
            "{}",
            String::from_utf8_lossy(&test.stderr)
        );
    }
}

/// 只在临时目录上操作，服务和登录任务使用 Fake。Node 只检查实际脚本的语法。
#[test]
#[ignore = "requires MIPCM_SETTINGS_FIXTURE pointing to the 6.0.2.47 version directory and Node.js"]
fn repair_dialog_on_manager_60247() {
    use crate::patches::{control_center, hotkey};
    let source =
        PathBuf::from(std::env::var_os("MIPCM_SETTINGS_FIXTURE").unwrap()).join(MANAGER_SCRIPT_REL);
    let installed = fs::read_to_string(&source).unwrap();
    let backup = backup_path(&source);
    let original = fs::read_to_string(if backup.exists() { backup } else { source }).unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let host = Fake::new();
    let script = manager_script(root, &original);
    let settings = |apply| {
        let keys = ["RemoteFileManager".to_owned()];
        control_center::plan_features(
            &root.join("6.0.2.47/XiaomiPCManager.dll"),
            Some(&script),
            None,
            apply,
            control_center::Selection::Only(&keys),
        )
        .unwrap()
        .commit()
        .unwrap();
    };
    run(&host, root, APPLY, false).unwrap();
    let manual = fs::read_to_string(&script).unwrap();
    assert!(manual.contains(r#"s("checkUpdate"===t/*MIPCPlus:repair-ui:1*/?9:0)"#));
    assert_eq!(original.len(), manual.len());
    hotkey::apply(&script).unwrap();
    settings(true);
    let combined = fs::read(&script).unwrap();
    run(&host, root, APPLY, false).unwrap();
    assert!(fs::read(&script).unwrap() == combined);
    let check = Command::new("node")
        .env_remove("NODE_OPTIONS")
        .arg("--check")
        .arg(&script)
        .output()
        .unwrap();
    assert!(
        check.status.success(),
        "{}",
        String::from_utf8_lossy(&check.stderr)
    );
    run(&host, root, Action::Revert, false).unwrap();
    assert_eq!(
        hotkey::current_state(&script).unwrap(),
        hotkey::PatchState::Patched
    );
    run(&host, root, APPLY, false).unwrap();
    assert!(fs::read(&script).unwrap() == combined);
    settings(false);
    hotkey::revert(&script).unwrap();
    assert!(fs::read_to_string(&script).unwrap() == manual);
    run(&host, root, Action::Revert, false).unwrap();
    assert!(fs::read_to_string(&script).unwrap() == original);
    assert!(fs::read_to_string(backup_path(&script)).unwrap() == original);

    fs::write(&script, &installed).unwrap();
    run(&host, root, APPLY, false).unwrap();
    assert!(
        status(&host, root)
            .unwrap()
            .lines
            .join("\n")
            .contains("仅手动")
    );
    run(&host, root, Action::Revert, false).unwrap();
    if installed.contains("/*MIPCPlus:repair-ui:1*/") {
        run(&host, root, APPLY, false).unwrap();
    }
    assert!(fs::read_to_string(script).unwrap() == installed);
}
