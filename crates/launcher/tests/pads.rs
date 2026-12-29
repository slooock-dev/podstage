//! Which event nodes are pads, and what their events become.

use std::cell::RefCell;
use std::collections::HashMap;
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use podstage_launcher::pads::{Backend, PadEvent, Pads, Probe, Ranges};
use podstage_sdlui::input::{PadButton, Raw, StickAxis};

#[derive(Default)]
struct State {
    /// Verdict per file name: true pad, false never a pad; absent not yet.
    verdict: HashMap<String, bool>,
    probed: Vec<String>,
    grabbed: Vec<bool>,
}

#[derive(Clone, Default)]
struct Fake(Rc<RefCell<State>>);

impl Backend for Fake {
    type Dev = File;
    fn probe(&self, path: &Path) -> Probe<File> {
        let name = path
            .file_name()
            .expect("name")
            .to_string_lossy()
            .into_owned();
        let mut s = self.0.borrow_mut();
        s.probed.push(name.clone());
        match s.verdict.get(&name) {
            Some(true) => Probe::Pad(
                File::open(path).expect("node"),
                Ranges {
                    x: (-32768, 32767),
                    y: (0, 255),
                },
            ),
            Some(false) => Probe::NotAPad,
            None => Probe::NotYet,
        }
    }
    fn grab(&self, _: &File, on: bool) {
        self.0.borrow_mut().grabbed.push(on);
    }
}

fn event(type_: u16, code: u16, value: i32) -> [u8; 24] {
    let mut b = [0u8; 24];
    b[16..18].copy_from_slice(&type_.to_ne_bytes());
    b[18..20].copy_from_slice(&code.to_ne_bytes());
    b[20..24].copy_from_slice(&value.to_ne_bytes());
    b
}

fn node(dir: &Path, name: &str) -> PathBuf {
    let p = dir.join(name);
    fs::write(&p, []).expect("node");
    p
}

#[test]
fn pad_node_handling() {
    podstage_testkit::covers!("F-LCH-04", "R-LCH-04", "T-LCH-06");
    let dir = tempfile::tempdir().expect("dir");
    let fake = Fake::default();
    fake.0.borrow_mut().verdict.insert("event0".into(), false);
    node(dir.path(), "event0");
    let late = node(dir.path(), "event1");
    node(dir.path(), "js0");
    let mut pads = Pads::new(dir.path(), fake.clone());
    pads.scan();
    pads.scan();
    let probed = |n: &str| fake.0.borrow().probed.iter().filter(|p| *p == n).count();
    assert_eq!(probed("event0"), 1, "a definitive rejection is remembered");
    assert_eq!(
        probed("event1"),
        2,
        "a node that is not ready is asked again"
    );
    assert_eq!(probed("js0"), 0);
    assert_eq!(pads.count(), 0);
    pads.grab(true);
    fake.0.borrow_mut().verdict.insert("event1".into(), true);
    pads.scan();
    assert_eq!(pads.count(), 1, "a node chowned later is picked up");
    assert_eq!(
        fake.0.borrow().grabbed,
        [true],
        "a pad found under the overlay is grabbed"
    );
    pads.grab(false);

    // Buttons, D-pad hat, sticks and Guide.
    let mut f = fs::OpenOptions::new()
        .append(true)
        .open(&late)
        .expect("node");
    for e in [
        event(1, 0x130, 1),
        event(1, 0x134, 1),
        event(1, 0x13b, 0),
        event(3, 0x10, -1),
        event(3, 0x10, 0),
        event(3, 1, 255),
        event(1, 0x13c, 1),
        event(1, 0x13c, 0),
    ] {
        f.write_all(&e).expect("write");
    }
    let got = pads.poll();
    let pad = 0;
    let b = |button, down| PadEvent::Raw(Raw::Pad { pad, button, down });
    assert_eq!(
        got,
        [
            b(PadButton::South, true),
            b(PadButton::North, true),
            b(PadButton::Start, false),
            b(PadButton::Left, true),
            b(PadButton::Left, false),
            b(PadButton::Right, false),
            PadEvent::Raw(Raw::Stick {
                pad,
                axis: StickAxis::Y,
                value: 32767
            }),
            PadEvent::Guide,
        ]
    );

    // A node gone and replaced: the old one is dropped, the new one read.
    fs::remove_file(&late).expect("unplug");
    pads.scan();
    assert_eq!(pads.count(), 0);
}
