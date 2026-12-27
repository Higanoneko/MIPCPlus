use super::*;
use crate::{
    infra::bytes,
    install::backup_path,
    patches::smart_share::table::{DOT, EXTS, Kind, WIDE_BEFORE},
};
use std::fs;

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
fn unknown_layout_is_rejected() {
    let data = vec![0u8; 4096];
    assert!(collect(&data, Kind::Ansi).is_err());
    assert!(collect(&data, Kind::Wide).is_err());
}

pub(in crate::patches) fn write_pair(dir: &Path, patched: bool) {
    fs::write(dir.join(SHARE_DLL), wide_table(patched, &[".m"], false)).unwrap();
    fs::write(dir.join(DROP_DLL), ansi_table(patched)).unwrap();
}

#[test]
fn shuffled_tables_round_trip_and_keep_the_first_backup() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    let mut wide = wide_table(false, &[".m", ".wsf"], true);
    let before_head = bytes::utf16z(".wsf");
    wide[64..64 + before_head.len()].copy_from_slice(&before_head);
    let ansi = ansi_table(false);
    fs::write(dir.join(SHARE_DLL), &wide).unwrap();
    fs::write(dir.join(DROP_DLL), &ansi).unwrap();
    assert_eq!(current_state(dir).unwrap().state, PatchState::Original);
    assert!(revert(dir).is_err());
    let plan = plan_apply(dir).unwrap();
    assert_eq!(plan.outcome.changed, 2);
    assert!(!backup_path(&dir.join(SHARE_DLL)).exists());
    plan.commit().unwrap();
    let status = current_state(dir).unwrap();
    assert_eq!(status.state, PatchState::Applied, "{status:?}");
    assert_eq!((status.applied, status.total), (43, 43));
    assert_eq!(apply(dir).unwrap(), PatchOutcome::AlreadyPatched);
    revert(dir).unwrap();
    assert_eq!(current_state(dir).unwrap().state, PatchState::Original);
    assert_eq!(plan_revert(dir).unwrap().outcome.unchanged, 2);
    for (file, original) in [(SHARE_DLL, wide), (DROP_DLL, ansi)] {
        let path = dir.join(file);
        assert_eq!(fs::read(&path).unwrap(), original);
        assert_eq!(fs::read(backup_path(&path)).unwrap(), original);
    }
}

#[test]
fn already_patched_files_require_the_originals() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    write_pair(dir, true);
    assert_eq!(current_state(dir).unwrap().state, PatchState::NeedsRecovery);
    assert!(apply(dir).is_err());
    assert!(revert(dir).is_err());
    for file in [SHARE_DLL, DROP_DLL] {
        let path = dir.join(file);
        assert!(!backup_path(&path).exists());
        fs::copy(&path, backup_path(&path)).unwrap();
    }
    assert_eq!(current_state(dir).unwrap().state, PatchState::External);
    assert!(revert(dir).is_err());
    assert_eq!(fs::read(dir.join(DROP_DLL)).unwrap(), ansi_table(true));
}

#[test]
fn mixed_entries_use_the_original_bytes_and_count_only_modified_files() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    write_pair(dir, false);
    apply(dir).unwrap();
    let path = dir.join(DROP_DLL);
    let mut partial = ansi_table(true);
    partial[32] = DOT;
    fs::write(&path, &partial).unwrap();
    let status = current_state(dir).unwrap();
    assert_eq!(status.state, PatchState::Partial);
    assert_eq!((status.applied, status.total), (42, 43));
    let plan = plan_apply(dir).unwrap();
    assert_eq!(
        plan.outcome,
        Report {
            changed: 1,
            unchanged: 1
        }
    );
    plan.commit().unwrap();
    assert_eq!(fs::read(&path).unwrap(), ansi_table(true));
    fs::write(&path, &partial).unwrap();
    revert(dir).unwrap();
    assert_eq!(fs::read(&path).unwrap(), ansi_table(false));
}

#[test]
fn invalid_backup_or_a_stale_second_file_blocks_both_writes() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    write_pair(dir, false);
    let share = dir.join(SHARE_DLL);
    let drop = dir.join(DROP_DLL);
    let stale = plan_apply(dir).unwrap();
    fs::write(&drop, b"updated").unwrap();
    assert!(stale.commit().is_err());
    assert_eq!(fs::read(&share).unwrap(), wide_table(false, &[".m"], false));
    fs::write(&drop, ansi_table(false)).unwrap();
    apply(dir).unwrap();
    let mut invalid = ansi_table(false);
    invalid[32] = b'?';
    fs::write(backup_path(&drop), &invalid).unwrap();
    assert_eq!(current_state(dir).unwrap().state, PatchState::External);
    assert!(revert(dir).is_err());
    assert!(apply(dir).is_err());
    assert_eq!(fs::read(&share).unwrap(), wide_table(true, &[".m"], false));
    assert_eq!(fs::read(backup_path(&drop)).unwrap(), invalid);
}

#[test]
fn missing_component_is_reported_before_any_write() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    let path = dir.join(DROP_DLL);
    fs::write(&path, ansi_table(false)).unwrap();
    assert_eq!(current_state(dir).unwrap().state, PatchState::Missing);
    assert!(apply(dir).is_err());
    assert!(!backup_path(&path).exists());
}

#[test]
fn ambiguous_or_sparse_tables_are_rejected() {
    let mut data = wide_table(false, &[".m"], false);
    data.resize(4096, 0);
    data.extend(wide_table(true, &[".m"], true));
    assert!(collect(&data, Kind::Wide).is_err());
    assert!(collect(&wide_table(false, &REST[..8], false), Kind::Wide).is_err());
    assert!(collect(&ansi_table(false)[..130], Kind::Ansi).is_err());
}

#[test]
#[ignore = "requires MIPCM_INCOMING_FIXTURE pointing to the original 6.0.2.47 MiSmartShare directory"]
fn real_tables_round_trip_on_temporary_copies() {
    use crate::{ops, patches::phone_drive};

    let source = std::path::PathBuf::from(std::env::var_os("MIPCM_INCOMING_FIXTURE").unwrap());
    let root = tempfile::tempdir().unwrap();
    let version = root.path().join("6.0.2.47");
    let dir = version.join("MiSmartShare");
    fs::create_dir_all(&dir).unwrap();
    for file in [SHARE_DLL, DROP_DLL] {
        fs::copy(source.join(file), dir.join(file)).unwrap();
    }
    let share = dir.join(SHARE_DLL);
    let before = current_state(&dir).unwrap();
    assert_eq!(before.state, PatchState::Original, "{before:?}");
    assert_eq!(before.total, 43);
    ops::apply_incoming_ext(Some(version.clone()), true).unwrap();
    let after = current_state(&dir).unwrap();
    assert_eq!(after.state, PatchState::Applied, "{after:?}");
    assert_eq!(after.applied, 43);
    ops::apply_incoming_ext(Some(dir.clone()), true).unwrap();
    assert_eq!(
        phone_drive::current_state(&share).unwrap().state,
        PatchState::Original
    );
    phone_drive::apply(&share).unwrap();
    ops::revert_incoming_ext(Some(version), true).unwrap();
    assert_eq!(
        phone_drive::current_state(&share).unwrap().state,
        PatchState::Applied
    );
    phone_drive::revert(&share).unwrap();
    for file in [SHARE_DLL, DROP_DLL] {
        let original = fs::read(source.join(file)).unwrap();
        assert!(fs::read(dir.join(file)).unwrap() == original);
        assert!(fs::read(backup_path(&dir.join(file))).unwrap() == original);
    }
}
