//! The autostart entries older versions wrote. This version's CLI runs
//! none of their forms as a tray (a bare launcher and `--tray` are
//! refused, `open` opens a browser), so setup retires each into the unit's
//! tray mark, and the doctor asks for that while one exists.

use std::fs;
use std::path::Path;

use podstage_core::doctor;
use podstage_core::run::Ctx;
use podstage_core::setup::{Install, desktop, unit};
use podstage_proto::api::{CheckStatus, LoginStart};
use podstage_testkit::{World, covers};

use crate::{ctx, host, lines};

/// The old forms: the `Exec=` after the launcher, and whether the entry
/// names a launcher that is gone.
const FORMS: [(&str, &str, bool); 5] = [
    ("0.10 window", "", false),
    ("0.10 tray", " --tray", false),
    ("open", " open", false),
    ("moved tray", " --tray", true),
    ("moved window", "", true),
];

fn old_entry(w: &World, ctx: &Ctx, tail: &str, gone: bool) -> std::path::PathBuf {
    let path = desktop::autostart_path(&ctx.paths).unwrap();
    let launcher = if gone {
        w.root().join("old/podstage.AppImage")
    } else {
        ctx.paths.appimage.clone().unwrap()
    };
    let env = if ctx.paths.instance.is_empty() {
        String::new()
    } else {
        format!("env PODSTAGE_INSTANCE={} ", ctx.paths.instance)
    };
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(
        &path,
        format!(
            "[Desktop Entry]\nType=Application\nExec={env}\"{}\"{tail}\nIcon=podstage\n",
            launcher.display()
        ),
    )
    .unwrap();
    path
}

fn world() -> World {
    let w = World::new();
    w.run().on("systemctl", ["--user"]).ok("");
    w.run().on("update-desktop-database", [""; 0]).ok("");
    w.run().on("id", ["-un"]).ok("player\n");
    w
}

fn assert_retired(w: &World, ctx: &Ctx, entry: &Path, form: &str) {
    assert!(!entry.exists(), "{form}: the entry stays");
    assert!(
        unit::read(&ctx.paths).unwrap().unwrap().tray,
        "{form}: no tray mark"
    );
    assert_eq!(
        desktop::login_start(ctx).unwrap(),
        LoginStart::Tray,
        "{form}"
    );
    let enable = format!("systemctl --user enable --now {}", ctx.paths.unit_name());
    assert!(lines(w).contains(&enable), "{form}: {:?}", lines(w));
}

#[test]
fn test_setup_retires_every_old_autostart_form() {
    covers!("F-TRY-01", "R-LOC-09");
    for (form, tail, gone) in FORMS {
        // The doctor asks, and the desktop refresh retires it.
        let w = world();
        let c = ctx(&w);
        let entry = old_entry(&w, &c, tail, gone);
        let row = doctor::run_on(&c, &host(&w), "desktop-entries").unwrap();
        assert_eq!(row.status, CheckStatus::Warn, "{form}: {}", row.detail);
        assert_eq!(row.fix.map(|f| f.id), Some("desktop.refresh"), "{form}");
        let changed = podstage_core::setup::refresh_entries(&c, &Install::of(&c.paths)).unwrap();
        assert_eq!(changed, std::slice::from_ref(&entry), "{form}");
        assert_retired(&w, &c, &entry, form);
        let row = doctor::run_on(&c, &host(&w), "desktop-entries").unwrap();
        assert_eq!(row.status, CheckStatus::Ok, "{form}: {}", row.detail);

        // The unit's install retires it too.
        let w = world();
        let c = ctx(&w);
        let entry = old_entry(&w, &c, tail, gone);
        assert!(podstage_core::setup::install_unit(&c).unwrap(), "{form}");
        assert_retired(&w, &c, &entry, form);
    }

    // An instance's entry, `env PODSTAGE_INSTANCE=<name>` before the
    // launcher, belongs to that instance.
    let w = world();
    let mut dev = ctx(&w);
    dev.paths.instance = "dev".to_owned();
    let entry = old_entry(&w, &dev, " --tray", false);
    podstage_core::setup::refresh_entries(&dev, &Install::of(&dev.paths)).unwrap();
    assert_retired(&w, &dev, &entry, "instance");
}

#[test]
fn test_an_autostart_entry_of_another_install_stays() {
    covers!("F-TRY-01");
    let w = world();
    let ctx = ctx(&w);
    let path = desktop::autostart_path(&ctx.paths).unwrap();
    let other = w.root().join("opt/podstage-other");
    fs::create_dir_all(other.parent().unwrap()).unwrap();
    fs::write(&other, "").unwrap();
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let text = format!("[Desktop Entry]\nExec=\"{}\" --tray\n", other.display());
    fs::write(&path, &text).unwrap();
    assert!(
        podstage_core::setup::refresh_entries(&ctx, &Install::of(&ctx.paths))
            .unwrap()
            .is_empty()
    );
    assert!(!podstage_core::setup::install_unit(&ctx).unwrap());
    assert_eq!(fs::read_to_string(&path).unwrap(), text);
    assert!(!unit::read(&ctx.paths).unwrap().unwrap().tray);
}

/// Another copy of podstage that exists, at `name` below the world's root.
fn other_copy(w: &World, name: &str) -> std::path::PathBuf {
    let other = w.root().join(name);
    fs::create_dir_all(other.parent().unwrap()).unwrap();
    fs::write(&other, "another copy").unwrap();
    other
}

/// Installs a unit that starts `launcher`, without the tray mark.
fn unit_of(c: &podstage_core::run::Ctx, launcher: &std::path::Path) {
    let path = unit::path(&c.paths).unwrap();
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, unit::text(&c.paths, launcher, false).unwrap()).unwrap();
}

#[test]
fn test_autostart_entry_of_a_gone_launcher_is_taken_over() {
    // A start of this copy retires it into the unit's tray mark, the unit
    // written for this copy: a unit of the same gone file, and one of this
    // copy.
    covers!("F-TRY-01", "R-LOC-09");
    for gone_unit in [true, false] {
        let w = world();
        let c = ctx(&w);
        let launcher = if gone_unit {
            w.root().join("old/podstage.AppImage")
        } else {
            c.paths.appimage.clone().unwrap()
        };
        unit_of(&c, &launcher);
        let entry = old_entry(&w, &c, " --tray", true);
        let changed = podstage_core::setup::take_over(&c);
        assert!(changed.contains(&entry), "{changed:?}");
        assert_retired(&w, &c, &entry, "gone");
        let unit = unit::read(&c.paths).unwrap().unwrap();
        assert_eq!(unit.launcher, c.paths.appimage.clone());
    }
}

#[test]
fn test_autostart_entry_of_this_launcher_is_rewritten_when_outdated() {
    // This program writes no autostart entry: the current form of a tray
    // login start is the unit's mark, so a start retires every older form.
    covers!("F-TRY-01", "R-LOC-09");
    for (form, tail, gone) in FORMS.into_iter().filter(|f| !f.2) {
        let w = world();
        let c = ctx(&w);
        unit_of(&c, c.paths.appimage.as_deref().unwrap());
        let entry = old_entry(&w, &c, tail, gone);
        let changed = podstage_core::setup::take_over(&c);
        assert!(changed.contains(&entry), "{form}: {changed:?}");
        assert_retired(&w, &c, &entry, form);
        // Retired, nothing is left for the next start.
        assert!(podstage_core::setup::take_over(&c).is_empty(), "{form}");
    }
}

#[test]
fn test_autostart_entry_without_a_unit_stays_and_installs_none() {
    // The retire writes the tray mark into the unit: with none installed
    // it would install one with this run's folders. A start installs no
    // unit, so the entry stays for setup.
    covers!("F-TRY-01", "R-LOC-09");
    for (form, tail, gone) in FORMS {
        let w = world();
        let c = ctx(&w);
        let entry = old_entry(&w, &c, tail, gone);
        let before = fs::read_to_string(&entry).unwrap();
        let changed = podstage_core::setup::take_over(&c);
        assert!(!changed.contains(&entry), "{form}: {changed:?}");
        assert_eq!(fs::read_to_string(&entry).unwrap(), before, "{form}");
        assert!(unit::read(&c.paths).unwrap().is_none(), "{form}");
        assert!(
            !lines(&w).iter().any(|l| l.starts_with("systemctl ")),
            "{form}"
        );
    }
}

#[test]
fn test_autostart_entry_of_another_existing_copy_is_never_touched() {
    covers!("F-TRY-01");
    let w = world();
    let c = ctx(&w);
    let path = desktop::autostart_path(&c.paths).unwrap();
    let other = other_copy(&w, "opt/podstage-other");
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let text = format!("[Desktop Entry]\nExec=\"{}\" --tray\n", other.display());
    fs::write(&path, &text).unwrap();
    assert!(podstage_core::setup::take_over(&c).is_empty());
    assert_eq!(fs::read_to_string(&path).unwrap(), text);
    assert!(unit::read(&c.paths).unwrap().is_none());

    // An entry of a gone file while another copy's unit stands: retired, it
    // would take that unit over. Both stay for that copy's own start.
    let unit_path = unit::path(&c.paths).unwrap();
    fs::create_dir_all(unit_path.parent().unwrap()).unwrap();
    let theirs = unit::text(&c.paths, &other, false).unwrap();
    fs::write(&unit_path, &theirs).unwrap();
    let entry = old_entry(&w, &c, " --tray", true);
    let before = fs::read_to_string(&entry).unwrap();
    assert!(podstage_core::setup::take_over(&c).is_empty());
    assert_eq!(fs::read_to_string(&entry).unwrap(), before);
    assert_eq!(fs::read_to_string(&unit_path).unwrap(), theirs);
    assert!(!lines(&w).iter().any(|l| l.starts_with("systemctl ")));
}
