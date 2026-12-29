//! A move cut short and taken up by the next one.

use super::*;

/// A progress that ends the move like a kill at the `n`-th line that
/// starts with `at`: the unwind runs no undo, the locks go with it.
/// `resume_unwind` prints nothing.
struct KillAt {
    at: &'static str,
    left: std::cell::Cell<u32>,
}

impl Progress for KillAt {
    fn step(&self, line: &str) {
        if line.starts_with(self.at) {
            self.left.set(self.left.get() - 1);
            if self.left.get() == 0 {
                std::panic::resume_unwind(Box::new("killed"));
            }
        }
    }
}

#[test]
fn test_a_root_move_cut_short_is_undone_by_the_next_one() {
    covers!("R-CFG-15", "R-SBX-06", "R-SBX-02", "R-SBX-11");
    let w = world();
    w.sandboxes(&[("stream-a", 47989, ""), ("stream-b", 48289, "")]);
    put(&w.homes().join("stream-a/f"), "a");
    put(&w.homes().join("stream-b/f"), "b");
    let storage = |home: &Path| overlay::root(&w.ctx, home).join("slot/upper/u");
    put(&storage(&w.homes().join("stream-a")), "u");
    let target = target_of(&w);
    let file = w.file_text();
    // Killed once stream-a moved: its HOME and overlay storage stand at the
    // new root, the config names the old one.
    w.idle();
    let kill = KillAt {
        at: "moving the HOME of",
        left: std::cell::Cell::new(2),
    };
    let cut = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        sandbox::move_root(&w.ctx, &target, &kill)
    }));
    assert!(cut.is_err(), "the move ran past the kill");
    assert!(target.join("stream-a/f").exists() && !w.homes().join("stream-a").exists());
    assert_eq!(w.file_text(), file);
    w.fake.finish();
    // A delete with data of either sandbox is refused: the HOME it names
    // is not where the data is.
    for name in ["stream-a", "stream-b"] {
        let e = sandbox::delete(&w.ctx, &sid(name), true, &Lines::default()).unwrap_err();
        assert_eq!(e.code, Code::MoveUnfinished, "{name}: {e}");
        assert!(e.detail.contains("move the sandbox root again"), "{e}");
    }
    // A rename or a host login of either is refused too: renamed, the
    // config would name a HOME the move left behind; a login would make a
    // second HOME at the place the config names.
    let req = HostLoginPrepare::default();
    for name in ["stream-a", "stream-b"] {
        let e = sandbox::rename(&w.ctx, &sid(name), &sid("stream-x")).unwrap_err();
        assert_eq!(e.code, Code::MoveUnfinished, "rename {name}: {e}");
        let e = hostlogin::check(&w.ctx, &sid(name), &Caller::Local, &req).unwrap_err();
        assert_eq!(e.code, Code::MoveUnfinished, "login check {name}: {e}");
        let e = hostlogin::prepare(&w.ctx, &sid(name), &Caller::Local, &req, &Lines::default())
            .unwrap_err();
        assert_eq!(e.code, Code::MoveUnfinished, "login {name}: {e}");
    }
    assert!(!w.homes().join("stream-a").exists());
    assert_eq!(w.file_text(), file);
    assert_eq!(w.cfg().sandboxes.len(), 2);
    // The next root move undoes the cut one from the disk, then moves.
    w.idle();
    assert_eq!(
        sandbox::move_root(&w.ctx, &target, &Lines::default()).unwrap(),
        target
    );
    assert_eq!(fs::read_to_string(target.join("stream-a/f")).unwrap(), "a");
    assert_eq!(fs::read_to_string(target.join("stream-b/f")).unwrap(), "b");
    assert!(storage(&target.join("stream-a")).exists());
    assert_eq!(w.cfg().app.sandbox_root, target.to_str().unwrap());
    w.fake.finish();
}
