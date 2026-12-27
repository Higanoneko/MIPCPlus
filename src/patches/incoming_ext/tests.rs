use super::*;
use crate::install::FilePlan;
use crate::patches::smart_share::table::{EXTS, WIDE_BEFORE};

/// 除表头四项外，剩余 18 项（顺序与真实表无关，定位不依赖顺序）。
const REST: [&str; 18] = [
    ".sct", ".pif", ".wsf", ".vbe", ".exe", ".wsh", ".bat", ".com", ".hta", ".dll", ".scr", ".vbs",
    ".reg", ".cmd", ".msi", ".js", ".ps", ".ps1",
];

fn ansi_item(body: &mut Vec<u8>, lead: u8, text: &str, pad: usize) {
    body.push(lead);
    body.extend_from_slice(&text.as_bytes()[1..]);
    body.resize(body.len() + pad, 0);
}

fn ansi_table(patched: bool) -> Vec<u8> {
    let lead = if patched { BANG } else { DOT };
    let mut body = Vec::new();
    // 与真实表一致：.lnk/.msp/.msc 补齐 8 字节，.m 补齐 4 字节。
    ansi_item(&mut body, lead, ".lnk", 4);
    ansi_item(&mut body, lead, ".m", 2);
    ansi_item(&mut body, lead, ".msp", 4);
    ansi_item(&mut body, lead, ".msc", 4);
    for ext in REST {
        ansi_item(&mut body, lead, ext, 4);
    }
    let mut data = vec![0x90; 32];
    data.extend_from_slice(&body);
    data.extend_from_slice(&[0u8; 64]);
    data
}

fn wide_table(patched: bool, skip: &[&str], reverse: bool) -> Vec<u8> {
    let mut body = Vec::new();
    let head = if patched { "!lnk" } else { ".lnk" };
    body.extend_from_slice(&bytes::utf16z(head));
    let mut exts: Vec<&str> = EXTS
        .iter()
        .copied()
        .filter(|e| *e != ".lnk" && !skip.contains(e))
        .collect();
    if reverse {
        exts.reverse();
    }
    for ext in exts {
        let text = format!("{}{}", if patched { "!" } else { "." }, &ext[1..]);
        body.extend_from_slice(&bytes::utf16z(&text));
    }
    let mut data = vec![0u8; WIDE_BEFORE];
    data.extend_from_slice(&body);
    data.extend_from_slice(&[0u8; 64]);
    data
}

#[test]
fn ansi_table_is_located_and_reports_original_state() {
    let data = ansi_table(false);
    let entries = collect(&data, Kind::Ansi).expect("定位 ANSI 表");
    assert_eq!(entries.len(), EXTS.len());
    assert!(entries.iter().all(|entry| !entry.applied));
    assert!(entries.iter().all(|entry| data[entry.offset] == DOT));
}

#[test]
fn wide_table_tolerates_missing_and_shuffled_items() {
    let data = wide_table(false, &[".m"], true);
    let entries = collect(&data, Kind::Wide).expect("定位宽字符表");
    assert_eq!(entries.len(), EXTS.len() - 1);
    assert!(entries.iter().all(|entry| !entry.applied));
}

#[test]
fn patched_tables_still_parse_as_applied() {
    for kind in [Kind::Ansi, Kind::Wide] {
        let data = match kind {
            Kind::Ansi => ansi_table(true),
            Kind::Wide => wide_table(true, &[".m"], false),
        };
        let entries = collect(&data, kind).expect("已解锁状态可复核");
        assert!(entries.iter().all(|entry| entry.applied), "{kind:?}");
    }
}

#[test]
fn duplicated_item_is_rejected() {
    let mut data = ansi_table(false);
    data.extend_from_slice(b".exe\0");
    let error = collect(&data, Kind::Ansi).expect_err("重复表项应中止");
    assert!(error.to_string().contains(".exe"), "{error}");
}

#[test]
fn auto_apply_flag_on_wrong_data_is_rejected() {
    let data = vec![0u8; 4096];
    assert!(collect(&data, Kind::Ansi).is_err());
    assert!(collect(&data, Kind::Wide).is_err());
}

fn write_pair(dir: &Path, patched: bool) {
    std::fs::write(dir.join(SHARE_DLL), wide_table(patched, &[".m"], false)).unwrap();
    std::fs::write(dir.join(DROP_DLL), ansi_table(patched)).unwrap();
}

#[test]
fn apply_and_revert_round_trip_creates_and_uses_backup() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    write_pair(dir, false);

    let status = current_state(dir).unwrap();
    assert_eq!(status.state, PatchState::Original);
    assert_eq!(status.applied, 0);

    let Preparation::Change(changes) = prepare_selected(dir, true).unwrap() else {
        panic!("原始状态应用时应有改动");
    };
    assert_eq!(changes.len(), 2);
    FilePlan::new(changes, ()).commit().unwrap();

    let status = current_state(dir).unwrap();
    assert_eq!(status.state, PatchState::Applied);
    assert_eq!(status.applied, status.total);
    assert!(install::backup_path(&dir.join(SHARE_DLL)).is_file());

    let Preparation::Change(changes) = prepare_selected(dir, false).unwrap() else {
        panic!("已应用状态还原时应有改动");
    };
    FilePlan::new(changes, ()).commit().unwrap();
    assert_eq!(current_state(dir).unwrap().state, PatchState::Original);
}

#[test]
fn already_patched_files_without_backup_rebuild_original() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    write_pair(dir, true);

    let status = current_state(dir).unwrap();
    assert_eq!(status.state, PatchState::Applied);
    assert!(status.note.is_some(), "应提示缺少原始备份");

    let Preparation::Change(changes) = prepare_selected(dir, false).unwrap() else {
        panic!("缺少备份时还原应重建原件");
    };
    FilePlan::new(changes, ()).commit().unwrap();
    assert_eq!(current_state(dir).unwrap().state, PatchState::Original);
    let backup = std::fs::read(install::backup_path(&dir.join(DROP_DLL))).unwrap();
    assert_eq!(
        collect(&backup, Kind::Ansi)
            .unwrap()
            .iter()
            .filter(|e| e.applied)
            .count(),
        0
    );
}

#[test]
fn missing_component_is_reported_instead_of_failing() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    std::fs::write(dir.join(DROP_DLL), ansi_table(false)).unwrap();

    let status = current_state(dir).unwrap();
    assert_eq!(status.state, PatchState::Missing);
    assert!(matches!(
        prepare_selected(dir, true).unwrap(),
        Preparation::Incompatible(_)
    ));
}
