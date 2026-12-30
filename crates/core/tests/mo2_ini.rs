//! `ModOrganizer.ini` as a game can write it: the bounds of a parse, the
//! cost of a large file, hostile shapes. Every answer here is one of the
//! reader's two: the instance as the ini says, or no MO2 data.

use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::time::{Duration, Instant};

use podstage_core::games::mo2;
use podstage_testkit::covers;

use crate::mo2_support::{ALL, instance};

use crate::mo2_support;

/// Sections and keys a parse takes, as `games::mo2` documents them.
const SECTIONS_MAX: usize = 4096;
const KEYS_MAX: usize = 16384;

/// `n` sections of one key each.
fn sections(n: usize) -> String {
    (0..n).map(|i| format!("[s{i}]\nk=v\n")).collect()
}

/// `[customExecutables]` with `n` keys, one title each.
fn keys(n: usize) -> String {
    let rows: String = (1..=n)
        .map(|i| format!("{i}\\title=Example Game {i}\n"))
        .collect();
    format!("[customExecutables]\n{rows}")
}

#[test]
fn test_an_ini_past_the_section_bound_reads_as_no_mo2() {
    covers!("F-GAC-10");
    let dir = tempfile::tempdir().unwrap();
    let at = instance(&dir.path().join("at"), sections(SECTIONS_MAX));
    assert!(mo2::read(&at, ALL).unwrap().is_some());
    // A section repeated is one section; DEFAULT is none.
    let again = format!("{}[s0]\nk=w\n[DEFAULT]\nd=x\n", sections(SECTIONS_MAX));
    let again = instance(&dir.path().join("again"), again);
    assert!(mo2::read(&again, ALL).unwrap().is_some());
    // One more: as an ini that does not parse, never a part of the list.
    let past = instance(&dir.path().join("past"), sections(SECTIONS_MAX + 1));
    assert!(mo2::read(&past, ALL).unwrap().is_none());
}

#[test]
fn test_an_ini_past_the_key_bound_reads_as_no_mo2() {
    covers!("F-GAC-10");
    let dir = tempfile::tempdir().unwrap();
    let at = instance(&dir.path().join("at"), keys(KEYS_MAX));
    assert_eq!(mo2::read(&at, ALL).unwrap().unwrap().titles.len(), KEYS_MAX);
    // A key repeated is one key, at its first place with its last value.
    let mut again = keys(KEYS_MAX);
    again.push_str("1\\title=Demo Racer\n");
    let again = mo2::read(&instance(&dir.path().join("again"), again), ALL)
        .unwrap()
        .unwrap();
    assert_eq!(again.titles.len(), KEYS_MAX);
    assert_eq!(again.titles[0], "Demo Racer");
    // The keys of every section count, DEFAULT's included.
    let spread = format!("[DEFAULT]\nd=x\n{}", keys(KEYS_MAX));
    let spread = instance(&dir.path().join("spread"), spread);
    assert!(mo2::read(&spread, ALL).unwrap().is_none());
    let past = instance(&dir.path().join("past"), keys(KEYS_MAX + 1));
    assert!(mo2::read(&past, ALL).unwrap().is_none());
}

/// About 100 KiB times `scale` of distinct executables rows: two keys of
/// some 60 bytes each per row.
fn many_keys(scale: usize) -> String {
    let rows: String = (1..=800 * scale)
        .map(|i| {
            format!(
                "{i}\\title=Example Game {i:05} with a title as long as some are\n\
                 {i}\\binary=C:/Games/Example Game/bin/example_{i:05}.exe\n"
            )
        })
        .collect();
    format!("[General]\nselected_profile=Default\n[customExecutables]\n{rows}")
}

/// About 100 KiB times `scale` of distinct sections whose names differ
/// only at their end.
fn many_sections(scale: usize) -> String {
    let pad = "x".repeat(230);
    (0..400 * scale)
        .map(|i| format!("[Section {pad} {i:05}]\nk=v\n"))
        .collect()
}

/// The least time of seven reads of `exe`.
fn fastest(exe: &Path) -> Duration {
    (0..7)
        .map(|_| {
            let start = Instant::now();
            assert!(mo2::read(exe, ALL).unwrap().is_some());
            start.elapsed()
        })
        .min()
        .unwrap()
}

#[test]
fn test_ten_times_the_ini_costs_less_than_thirty_times_the_time() {
    covers!("F-GAC-10");
    // A scan of the keys or sections per line grows with the square of the
    // input: ten times the input would cost about a hundred times the time.
    let dir = tempfile::tempdir().unwrap();
    for (name, make) in [
        ("keys", many_keys as fn(usize) -> String),
        ("sections", many_sections),
    ] {
        let large = make(10);
        assert!(large.len() as u64 <= mo2::INI_BYTES_MAX, "{name}");
        assert!(large.len() > 900 * 1024, "{name}: {}", large.len());
        let small = instance(&dir.path().join(format!("{name}-small")), make(1));
        let large = instance(&dir.path().join(format!("{name}-large")), large);
        let (a, b) = (fastest(&small), fastest(&large));
        assert!(b < a * 30, "{name}: {a:?} for a tenth, {b:?} for all");
    }
}

// Hostile shapes. A game can write the ini; each shape answers one of the
// reader's two answers, and every path the ini names is walked with the
// caller's judge whatever it reads as.

/// An instance in a new folder with the ini `bytes`, and that folder.
fn hostile(bytes: &[u8]) -> (tempfile::TempDir, std::path::PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let exe = instance(&dir.path().join("mo2"), bytes);
    (dir, exe)
}

#[test]
fn test_bytes_that_are_not_utf8_read_as_replacement_characters() {
    covers!("F-GAC-10");
    // Safe: a replaced byte changes text, never a path to another file;
    // the profile folder named by the raw bytes is not found.
    let ini = b"[General]\nselected_profile=Def\xffault\n\
                [customExecutables]\n1\\title=Example \xff Game\n";
    let (_dir, exe) = hostile(ini);
    let folder = exe.parent().unwrap();
    let raw = folder
        .join("profiles")
        .join(OsStr::from_bytes(b"Def\xffault"));
    std::fs::create_dir_all(&raw).unwrap();
    std::fs::write(raw.join("settings.ini"), "[General]\nLocalSettings=true\n").unwrap();
    let info = mo2::read(&exe, ALL).unwrap().unwrap();
    assert_eq!(info.titles, ["Example \u{fffd} Game"]);
    assert_eq!(info.profile, "Def\u{fffd}ault");
    assert_eq!(info.profile_dir, None);
}

#[test]
fn test_utf16_with_a_bom_reads_as_no_mo2() {
    covers!("F-GAC-10");
    // Safe: the first line is no section, so nothing of the file is used
    // and no path in it is walked. MO2 writes UTF-8.
    let mut ini = vec![0xff, 0xfe];
    for unit in "[General]\r\nselected_profile=Default\r\n".encode_utf16() {
        ini.extend_from_slice(&unit.to_le_bytes());
    }
    let (_dir, exe) = hostile(&ini);
    assert!(mo2::read(&exe, ALL).unwrap().is_none());
}

#[test]
fn test_a_nul_in_a_value_stays_text() {
    covers!("F-GAC-10");
    // Safe: a title is compared and shown, never opened; arguments that
    // carry it are refused by `mo2_starts` (a control character).
    let (_dir, exe) = hostile(b"[customExecutables]\n1\\title=Example\0Game\n");
    let info = mo2::read(&exe, ALL).unwrap().unwrap();
    assert_eq!(info.titles, ["Example\0Game"]);
}

#[test]
fn test_a_nul_in_a_profile_name_names_no_profile() {
    covers!("F-GAC-10");
    // Safe: the open of a name with a NUL fails as a whole; it is never
    // cut at the NUL, so the folder `Def` is not reached.
    let (_dir, exe) = hostile(b"[General]\nselected_profile=Def\0ault\n");
    let folder = exe.parent().unwrap();
    mo2_support::profile(&folder.join("profiles"), "Def", true, &["Exampleprefs.ini"]);
    let info = mo2::read(&exe, ALL).unwrap().unwrap();
    assert_eq!(info.profile, "Def\0ault");
    assert_eq!(info.profile_dir, None);
    assert!(mo2::own_suggestions(&info).is_empty());
}

#[test]
fn test_a_unc_path_is_a_local_path_from_the_root() {
    covers!("F-GAC-10");
    // Safe: `\\host\share` reads as `/host/share` below `/`, never as a
    // network share, and is walked with the judge from `/` on.
    let ini = b"[General]\nselected_profile=Default\n\
                [Settings]\nbase_directory=\\\\\\\\host\\\\share\\\\x\n";
    let (_dir, exe) = hostile(ini);
    let judged = std::cell::RefCell::new(Vec::new());
    let judge = |p: &Path, _: podstage_core::fsx::Place| {
        judged.borrow_mut().push(p.to_owned());
        !p.starts_with("/host")
    };
    let info = mo2::read(&exe, &judge).unwrap().unwrap();
    assert_eq!(info.profiles_root, Path::new("/host/share/x/profiles"));
    assert_eq!(info.profile_dir, None);
    let judged = judged.take();
    assert!(judged.iter().any(|p| p.starts_with("/host")), "{judged:?}");
}

#[test]
fn test_a_drive_letter_alone_is_the_instance_folder() {
    covers!("F-GAC-10");
    // Safe: the drive is dropped and nothing is left, as an empty
    // `base_directory`: the profiles below the instance.
    let (_dir, exe) =
        hostile(b"[General]\nselected_profile=Default\n[Settings]\nbase_directory=C:\n");
    let folder = exe.parent().unwrap();
    mo2_support::profile(&folder.join("profiles"), "Default", false, &[]);
    let info = mo2::read(&exe, ALL).unwrap().unwrap();
    assert_eq!(info.profiles_root, folder.join("profiles"));
    assert_eq!(info.profile_dir, Some(folder.join("profiles/Default")));
}

#[test]
fn test_a_relative_base_directory_lies_below_the_instance() {
    covers!("F-GAC-10");
    // Safe: a relative path is joined below the instance folder and walked
    // with the judge like any other.
    let ini = b"[General]\nselected_profile=Default\n[Settings]\nbase_directory=mods\\\\base\n";
    let (_dir, exe) = hostile(ini);
    let folder = exe.parent().unwrap();
    let root = folder.join("mods/base/profiles");
    mo2_support::profile(&root, "Default", false, &[]);
    let info = mo2::read(&exe, ALL).unwrap().unwrap();
    assert_eq!(info.profiles_root, root);
    assert_eq!(info.profile_dir, Some(root.join("Default")));
    let refuse = |p: &Path, _: podstage_core::fsx::Place| !p.starts_with(folder.join("mods"));
    assert_eq!(mo2::read(&exe, &refuse).unwrap().unwrap().profile_dir, None);
}

#[test]
fn test_dot_dot_parts_that_leave_the_base_are_judged_where_they_land() {
    covers!("F-GAC-10");
    // Safe: `..` is folded by the walk before a component is touched, so the
    // judge sees the folder the path lands in, not the base it starts at.
    let ini = b"[General]\nselected_profile=Default\n\
                [Settings]\nprofiles_directory=..\\\\elsewhere\\\\profiles\n";
    let (dir, exe) = hostile(ini);
    let elsewhere = dir.path().join("elsewhere");
    mo2_support::profile(&elsewhere.join("profiles"), "Default", false, &[]);
    let open = mo2::read(&exe, ALL).unwrap().unwrap();
    assert_eq!(open.profile_dir, Some(elsewhere.join("profiles/Default")));
    let refuse = |p: &Path, _: podstage_core::fsx::Place| !p.starts_with(&elsewhere);
    assert_eq!(mo2::read(&exe, &refuse).unwrap().unwrap().profile_dir, None);
}
