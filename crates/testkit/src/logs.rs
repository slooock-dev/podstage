//! The logger of a test binary: it keeps every line, up to Trace, for the
//! whole process and per thread. A test binary installs no other logger.

use std::cell::RefCell;
use std::sync::{Mutex, Once};

use log::{Level, LevelFilter, Log, Metadata, Record};

use crate::lock;

static LINES: Mutex<Vec<String>> = Mutex::new(Vec::new());

thread_local! {
    static OWN: RefCell<Vec<(Level, String)>> = const { RefCell::new(Vec::new()) };
}

struct Capture;

impl Log for Capture {
    fn enabled(&self, _: &Metadata<'_>) -> bool {
        true
    }

    fn log(&self, record: &Record<'_>) {
        let text = record.args().to_string();
        lock(&LINES).push(format!("{}: {text}", record.level()));
        OWN.with(|own| own.borrow_mut().push((record.level(), text)));
    }

    fn flush(&self) {}
}

/// Installs the logger; once per process, later calls do nothing.
pub fn capture() {
    static INSTALL: Once = Once::new();
    INSTALL.call_once(|| {
        if log::set_logger(&Capture).is_ok() {
            log::set_max_level(LevelFilter::Trace);
        }
    });
}

/// Every line of the process so far, as `LEVEL: message`.
pub fn lines() -> Vec<String> {
    lock(&LINES).clone()
}

/// The lines this thread wrote since the last call.
pub fn take_thread() -> Vec<(Level, String)> {
    capture();
    OWN.with(RefCell::take)
}
