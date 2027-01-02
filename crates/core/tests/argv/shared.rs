//! This host's own Steam library (`steam::shared`) in a session: an
//! overlay whatever the sandbox says, and a folder a session writes (the
//! run that installs), so no link planted in it is followed.

use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

use podstage_core::games::mounts::Cause;
use podstage_core::games::places::writable_here;
use podstage_core::podman::argv::{Mount, Parts, Storage, args};
use podstage_core::steam::shared;
use podstage_testkit::covers;

use super::scene::{Scene, dir, left, scene, scene_with};

fn folder(s: &Scene) -> PathBuf {
    let folder = s.w.ctx.paths.default_steam_library();
    shared::ready(&s.w.ctx, &folder).unwrap();
    folder.join("steamapps")
}

#[test]
fn test_the_shared_folder_is_an_overlay_under_library_rw_too() {
    covers!("F-PRV-12", "F-RUN-01");
    for rest in ["", "library_rw = true\n"] {
        let s = scene_with("amd", rest);
        let shared = folder(&s);
        let spec = s.stream(Parts::default());
        let plain: Vec<(&Path, bool)> = spec
            .libraries
            .iter()
            .map(|f| (f.path.as_path(), matches!(f.storage, Storage::Plain)))
            .collect();
        assert!(plain.contains(&(shared.as_path(), false)), "{plain:?}");
        let lib = s.root().join("lib-a/steamapps");
        assert!(
            plain.contains(&(lib.as_path(), !rest.is_empty())),
            "{plain:?}"
        );
    }
}

/// Steam at work on orders updates whatever it finds outdated. Of the
/// desktop's libraries it can write the ordered games alone.
#[test]
fn test_orders_write_the_ordered_games_of_the_desktop_alone() {
    covers!("F-STM-03", "F-RUN-01");
    let s = scene_with("amd", "library_rw = true\n");
    let shared = folder(&s);
    let lib = s.root().join("lib-a/steamapps");
    let game = dir(&lib.join("common/Demo Racer"));
    let outside = dir(&s.root().join("outside"));
    let asked = || Parts::default().updating(vec![game.clone(), outside.clone()]);
    let spec = s.stream(asked());
    let how = |path: &Path| -> Vec<&Storage> {
        let of = spec.libraries.iter().filter(|f| f.path == path);
        of.map(|f| &f.storage).collect()
    };
    assert_eq!(how(&lib), [&Storage::ReadOnly]);
    assert_eq!(how(&game), [&Storage::Plain]);
    assert!(matches!(how(&shared)[..], [Storage::Overlay(_)]));
    assert!(how(&outside).is_empty(), "no folder of a library");
    let args = args(&spec);
    let at = |bind: String| args.iter().position(|a| *a == bind);
    let (lib, game) = (lib.display(), game.display());
    let below = at(format!("{lib}:{lib}:ro")).expect("the library, read-only");
    assert!(at(format!("{game}:{game}")).expect("the game") > below);

    // A sandbox with overlays has them in such a run too.
    let s = scene("amd");
    let game = dir(&s.root().join("lib-a/steamapps/common/Demo Racer"));
    let with = s.stream(Parts::default().updating(vec![game]));
    assert_eq!(with.libraries, s.stream(Parts::default()).libraries);
}

/// A run that installs mounts the folder writable: a link planted in it
/// must not carry a row or a host write of any sandbox elsewhere.
#[test]
fn test_a_link_planted_in_the_shared_folder_is_not_followed() {
    covers!("F-PRV-12", "R-RUN-20", "R-GAM-19");
    let s = scene("amd");
    let writes = writable_here(&s.w.ctx, &s.w.cfg()).unwrap();
    let below = s.w.ctx.paths.default_steam_library();
    assert!(
        !writes.folders.iter().any(|f| f.starts_with(&below)),
        "a host without the folder has no row for it"
    );

    let shared = folder(&s);
    let writes = writable_here(&s.w.ctx, &s.w.cfg()).unwrap();
    assert!(writes.folders.contains(&shared), "{:?}", writes.folders);
    let outside = dir(&s.root().join("outside"));
    let through = shared.join("common/Demo Racer");
    fs::create_dir_all(through.parent().unwrap()).unwrap();
    symlink(&outside, &through).unwrap();
    let mut parts = Parts::default();
    parts.mounts.push(Mount {
        path: through.clone(),
        writable: false,
    });
    let spec = s.stream(parts);
    assert_eq!(left(&spec), [(through, Cause::LinkInside(shared))]);
}
