//! The MO2 reader: titles and the start word from `ModOrganizer.ini`, the
//! ini's paths walked as claims, the profile INIs offered as own files.
//!
//! No reference recording holds an MO2 instance; the ini files here are
//! written by hand after the format MO2 writes (Qt's `QSettings`).

mod game_support;
mod mo2_support;

#[path = "game_files/fix.rs"]
mod fix;

use std::cell::RefCell;
use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use podstage_core::fsx::{self, Place};
use podstage_core::games::mo2::{self, Mo2Note};
use podstage_core::games::model::{self, Roots};
use podstage_core::games::own;
use podstage_testkit::covers;

use fix::*;
use mo2_support::{ALL, instance, profile, read};

/// A portable instance as MO2 writes it: CRLF, a BOM, Qt's quoting.
const INI: &str = "\u{feff}[General]\r\n\
gameName=Example Game\r\n\
selected_profile=@ByteArray(Default)\r\n\
; a comment\r\n\
\r\n\
[customExecutables]\r\n\
size=5\r\n\
1\\title=Example Game\r\n\
1\\binary=C:/Games/Example/example.exe\r\n\
2\\title=Example Launcher\r\n\
2\\binary=\"C:\\\\Games\\\\Example\\\\launcher.exe\"\r\n\
3\\title=Example Game\r\n\
3\\binary=C:/dup.exe\r\n\
4\\title=\r\n\
10\\title = Script Extender\r\n\
10\\binary : C:/Games/Example/example_SE_Loader.exe\r\n\
x\\title=Not A Row\r\n\
\r\n\
[Settings]\r\n\
language=en\r\n";

#[test]
fn test_mo2_titles_and_start_from_the_recorded_ini() {
    covers!("F-GAC-10");
    let f = fix();
    let dir = f.folder.join("mo2");
    let exe = instance(&dir, INI);
    profile(&dir.join("profiles"), "Default", false, &[]);
    let info = read(&exe);
    assert_eq!(
        info.titles,
        ["Example Game", "Example Launcher", "Script Extender"]
    );
    assert_eq!(
        info.binaries["Example Launcher"],
        "C:\\Games\\Example\\launcher.exe"
    );
    assert_eq!(info.profile, "Default");
    assert_eq!(info.folder, dir);
    assert_eq!(info.profile_dir, Some(dir.join("profiles/Default")));
    assert!(!info.local_settings);

    // A listed title in the start word wins.
    let start = |args: &str| mo2::default_start(&info, args);
    assert_eq!(
        start("\"moshortcut://:Example Launcher\""),
        "Example Launcher"
    );
    assert_eq!(start("-p Default"), "Script Extender");
    assert_eq!(start("\"moshortcut://:Missing\""), "Script Extender");
    // Without a script extender the first row; without rows the MO2 window.
    let plain = INI.replace("example_SE_Loader.exe", "tool.exe");
    let other = instance(&f.folder.join("mo2-plain"), &plain);
    assert_eq!(mo2::default_start(&read(&other), ""), "Example Game");
    let empty = instance(&f.folder.join("mo2-empty"), "[General]\n");
    let empty = read(&empty);
    assert!(empty.titles.is_empty());
    assert_eq!(mo2::default_start(&empty, ""), "");
    // The direct start of arguments, and of arguments that do not split.
    assert_eq!(
        mo2::start_of("-p Default \"moshortcut://:Example Game\""),
        "Example Game"
    );
    assert_eq!(mo2::start_of("-p Default"), "");
    assert_eq!(mo2::start_of("\"moshortcut://:Example Game"), "");

    // Continuation lines and a repeated key: the last value, lines joined.
    let joined = instance(
        &f.folder.join("mo2-joined"),
        "[customExecutables]\n1\\title=Demo\n  Racer\n1\\title=Sample\n    Quest\n\n",
    );
    assert_eq!(read(&joined).titles, ["Sample\nQuest"]);
    // The name decides, in any case, as named and as reached.
    let lower = f.folder.join("mo2-lower");
    instance(&lower, INI);
    fs::rename(
        lower.join("ModOrganizer.exe"),
        lower.join("modorganizer.EXE"),
    )
    .unwrap();
    assert!(
        mo2::read(&lower.join("modorganizer.EXE"), ALL)
            .unwrap()
            .is_some()
    );
}

#[test]
fn test_start_word_is_swapped_in_args_and_nothing_else() {
    covers!("F-GAC-10");
    let swap = mo2::with_start;
    assert_eq!(
        swap("-p Default \"moshortcut://:Old Title\" --x", "New Title"),
        "-p Default \"moshortcut://:New Title\" --x"
    );
    // The instance is kept; a missing word is appended; "" drops it.
    assert_eq!(
        swap("\"moshortcut://Portable:Old\"", "Example Game"),
        "\"moshortcut://Portable:Example Game\""
    );
    assert_eq!(
        swap("-p Default", "Example Game"),
        "-p Default \"moshortcut://:Example Game\""
    );
    assert_eq!(swap("-p Default \"moshortcut://:Old\"", ""), "-p Default");
    assert_eq!(swap("", ""), "");
    // Every other word keeps its value, quoted for a shell.
    assert_eq!(
        swap(
            "-p 'My Profile' --name=it\\'s \"moshortcut://:Old\"",
            "Demo Racer"
        ),
        "-p 'My Profile' '--name=it'\"'\"'s' \"moshortcut://:Demo Racer\""
    );
    // Arguments that do not split come back unchanged.
    for bad in ["-p \"open", "-p 'open", "trailing\\"] {
        assert_eq!(swap(bad, "Example Game"), bad);
        assert_eq!(mo2::start_of(bad), "");
    }
    // A title with a shell character is quoted so it reads back as one word.
    for title in [
        "Example Game",
        "Say \"hi\"",
        "Cost $5",
        "Back\\slash",
        "Tick`tock`",
        "It's",
        "Tab\there",
    ] {
        let args = mo2::start_args(title, "");
        assert_eq!(mo2::start_of(&args), title, "{args}");
        assert_eq!(mo2::start_of(&swap(&args, title)), title);
    }
    assert_eq!(mo2::start_args("Cost $5", ""), "'moshortcut://:Cost $5'");
    assert_eq!(mo2::start_args("", "Portable"), "");

    // The desktop's arguments taken over: the start swapped, -p kept, notes.
    let f = fix();
    let exe = instance(&f.folder.join("mo2"), INI);
    let info = read(&exe);
    let taken = mo2::desktop_start(&info, "-p \"My Profile\" \"moshortcut://:Missing\" -x");
    assert_eq!(taken.start, "Script Extender");
    assert_eq!(
        taken.args,
        "-p 'My Profile' \"moshortcut://:Script Extender\" -x"
    );
    assert_eq!(taken.profile, "My Profile");
    assert_eq!(
        taken.notes,
        [Mo2Note::NotListed {
            old: "Missing".into(),
            start: "Script Extender".into()
        }]
    );
    let note = taken.notes[0].note();
    assert_eq!(
        note.key,
        "desktop start \"{old}\" is not listed in ModOrganizer.ini, starts \"{start}\""
    );
    assert_eq!(note.params["old"], "Missing");
    assert_eq!(note.params["start"], "Script Extender");
    let listed = mo2::desktop_start(&info, "--profile=Default \"moshortcut://:Example Game\"");
    assert_eq!(
        (listed.start.as_str(), listed.profile.as_str()),
        ("Example Game", "Default")
    );
    assert!(listed.notes.is_empty());
    let unreadable = mo2::desktop_start(&info, "-p \"open");
    assert_eq!(unreadable.args, "\"moshortcut://:Script Extender\"");
    assert_eq!(
        unreadable.notes,
        [Mo2Note::Unreadable {
            desktop: "-p \"open".into()
        }]
    );
}

#[test]
fn test_start_of_and_default_start_read_one_title() {
    covers!("F-GAC-10");
    let f = fix();
    let info = read(&instance(&f.folder.join("mo2"), INI));
    // Unquoted, the title runs to the end or to a word with a quote: the
    // plain words after the start word are its title too, as written.
    for (args, title) in [
        ("moshortcut://:Example Game", "Example Game"),
        ("-p Default moshortcut://:Example Game", "Example Game"),
        ("moshortcut://:Example Game \"--x\"", "Example Game"),
        ("moshortcut://:Example\tGame", "Example\tGame"),
        ("moshortcut://:Example Game -p Default", "Example Game"),
        ("moshortcut://:Example - Game", "Example - Game"),
        ("\"moshortcut://:Example Game\" --x", "Example Game"),
        ("'moshortcut://:Example Game'", "Example Game"),
        ("\"moshortcut://:Example\" Game", "Example"),
    ] {
        assert_eq!(mo2::start_of(args), title, "{args}");
        let listed = if title == "Example Game" {
            title
        } else {
            "Script Extender"
        };
        assert_eq!(mo2::default_start(&info, args), listed, "{args}");
    }
    // The swap replaces every word of the title.
    assert_eq!(
        mo2::with_start("-p Default moshortcut://:Example Game", "Demo Racer"),
        "-p Default \"moshortcut://:Demo Racer\""
    );
    let taken = mo2::desktop_start(&info, "-p Default moshortcut://:Example Game");
    assert_eq!(taken.start, "Example Game");
    assert_eq!(taken.args, "-p Default \"moshortcut://:Example Game\"");
    assert!(taken.notes.is_empty());
    // An option ends the title: a swap never drops it.
    let option = "moshortcut://:Example Game -p Default";
    assert_eq!(mo2::desktop_start(&info, option).profile, "Default");
    assert_eq!(
        mo2::desktop_start(&info, option).args,
        "\"moshortcut://:Example Game\" -p Default"
    );
    assert_eq!(mo2::with_start(option, ""), "-p Default");
    let other = mo2::desktop_start(&info, "moshortcut://:Demo Racer -x");
    assert_eq!(
        other.notes,
        [Mo2Note::NotListed {
            old: "Demo Racer".into(),
            start: "Script Extender".into()
        }]
    );
}

#[test]
fn test_ini_paths_are_claims() {
    covers!("F-GAC-10");
    let f = fix();
    let dir = f.folder.join("mo2");
    let fenced = f.world.root().join("home/fenced");
    profile(
        &fenced.join("profiles"),
        "Default",
        true,
        &["Exampleprefs.ini"],
    );
    let judge = |p: &Path, _: Place| !p.starts_with(&fenced);
    let reached = Rc::new(RefCell::new(Vec::<PathBuf>::new()));
    let fenced_rel = fenced.strip_prefix("/").unwrap().display().to_string();
    let cases = [
        // A base folder elsewhere, written the Windows way.
        format!(
            "[Settings]\nbase_directory=Z:\\\\{}\n",
            fenced_rel.replace('/', "\\\\")
        ),
        // A profiles folder that leaves the base by `..`.
        "[Settings]\nprofiles_directory=%BASE_DIR%/../../../../fenced/profiles\n".to_owned(),
        // The profiles folder below the instance, a link into the fence.
        String::new(),
    ];
    for (i, settings) in cases.iter().enumerate() {
        let at = dir.join(format!("case-{i}"));
        let ini = format!("[General]\nselected_profile=Default\n{settings}");
        let exe = instance(&at, &ini);
        if settings.is_empty() {
            symlink(fenced.join("profiles"), at.join("profiles")).unwrap();
        }
        // Without a judge the claim leads to the fenced profile.
        let open = read(&exe);
        assert_eq!(
            open.profile_dir,
            Some(fenced.join("profiles/Default")),
            "case {i}"
        );
        assert!(open.local_settings);
        assert_eq!(mo2::own_suggestions(&open).len(), 1);
        // With it nothing in the fence is opened: the profile is unknown.
        fsx::failpoint::set_hook({
            let reached = reached.clone();
            move |name, path| {
                if name == "walk" {
                    reached.borrow_mut().push(path.to_owned());
                }
            }
        });
        let judged = mo2::read(&exe, &judge).unwrap().unwrap();
        fsx::failpoint::clear_hook();
        assert_eq!(judged.profile, "Default");
        assert_eq!(judged.profile_dir, None, "case {i}");
        assert!(!judged.local_settings);
        assert!(mo2::own_suggestions(&judged).is_empty());
        let seen = reached.take();
        assert!(!seen.is_empty());
        assert!(seen.iter().all(|p| !p.starts_with(&fenced)), "{seen:?}");
        // A profile named by `-p` that holds a `/` names no profile.
        let other = mo2::for_profile(judged, "../../../../fenced/profiles/Default", ALL);
        assert_eq!(other.profile_dir, None);
    }
    // A start file the judge refuses is a refusal, not "no MO2".
    let exe = instance(&fenced.join("mo2"), INI);
    let e = mo2::read(&exe, &judge).unwrap_err();
    assert_eq!(e.code, podstage_proto::Code::Forbidden);
    f.no_path(&e);
}

#[test]
fn test_own_suggestions_pass_the_own_file_rules() {
    covers!("F-GAC-10", "F-GAC-09", "R-GAM-16");
    let f = fix();
    let dir = f.folder.join("mo2");
    let exe = instance(&dir, INI);
    let files = [
        "Examplegameprefs.ini",
        "EXAMPLEPREFS.INI",
        "a:prefs.ini",
        "Example.ini",
        "settingsprefs.ini.bak",
    ];
    let pdir = profile(&dir.join("profiles"), "Default", true, &files);
    symlink(f.outside().join("secret"), pdir.join("linkprefs.ini")).unwrap();
    fs::create_dir(pdir.join("dirprefs.ini")).unwrap();
    let info = read(&exe);
    let got = mo2::own_suggestions(&info);
    assert_eq!(
        got,
        [
            pdir.join("EXAMPLEPREFS.INI"),
            pdir.join("Examplegameprefs.ini")
        ]
    );
    // Each one is a line the entry keeps as written and own::add takes.
    let roots = Roots::resolve(&f.ctx.paths);
    for path in &got {
        let text = path.to_str().unwrap();
        assert_eq!(&model::own_path(text, &roots).unwrap(), path);
        assert_eq!(own::problem(&f.game, path), None);
        let added = own::add(&f.ctx, &f.scope, &f.game, text).unwrap();
        assert_eq!(&added.host, path);
    }
    // Another profile by `-p`; one without local settings offers nothing.
    profile(
        &dir.join("profiles"),
        "Global",
        false,
        &["Exampleprefs.ini"],
    );
    let global = mo2::for_profile(info, "Global", ALL);
    assert_eq!(global.profile_dir, Some(dir.join("profiles/Global")));
    assert!(mo2::own_suggestions(&global).is_empty());
    for bad in ["", ".", "..", "a/b"] {
        let none = mo2::for_profile(read(&exe), bad, ALL);
        assert!(none.profile_dir.is_none() || bad.is_empty(), "{bad}");
    }
}

#[test]
fn test_an_unreadable_ini_reads_as_no_mo2() {
    covers!("F-GAC-10");
    let f = fix();
    let at = |name: &str| f.folder.join(name);
    // A line before the first section, a line without a delimiter, an empty key.
    for (i, ini) in [
        "key=value\n[General]\n",
        "[General]\njunk\n",
        "[General]\n=x\n",
    ]
    .iter()
    .enumerate()
    {
        let exe = instance(&at(&format!("bad-{i}")), ini);
        assert!(mo2::read(&exe, ALL).unwrap().is_none(), "{ini}");
    }
    // No ini; an ini that is a link or too large; a start file that is a link
    // to another name or a folder of that name.
    let exe = instance(&at("no-ini"), INI);
    fs::remove_file(at("no-ini").join(mo2::INI)).unwrap();
    assert!(mo2::read(&exe, ALL).unwrap().is_none());
    let exe = instance(&at("link-ini"), INI);
    fs::remove_file(at("link-ini").join(mo2::INI)).unwrap();
    fs::write(at("real.ini"), INI).unwrap();
    symlink(at("real.ini"), at("link-ini").join(mo2::INI)).unwrap();
    assert!(mo2::read(&exe, ALL).unwrap().is_none());
    let big = format!("{INI}{}", "; padding\n".repeat(110_000));
    let exe = instance(&at("big"), &big);
    assert!(mo2::read(&exe, ALL).unwrap().is_none());
    let other = instance(&at("other"), INI);
    fs::rename(&other, at("other/Other.exe")).unwrap();
    symlink(at("other/Other.exe"), &other).unwrap();
    assert!(mo2::read(&other, ALL).unwrap().is_none());
    fs::create_dir_all(at("folder/ModOrganizer.exe")).unwrap();
    assert!(
        mo2::read(&at("folder/ModOrganizer.exe"), ALL)
            .unwrap()
            .is_none()
    );
    assert!(
        mo2::read(&at("missing/ModOrganizer.exe"), ALL)
            .unwrap()
            .is_none()
    );
    assert!(
        mo2::read(Path::new("ModOrganizer.exe"), ALL)
            .unwrap()
            .is_none()
    );
}
