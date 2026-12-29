//! The process logger: `podstage: <level>: <message>` on stderr from Info
//! up. A line logged on a job's thread also lands in that job's log, so a
//! client sees what the core reported while the job ran. Without an
//! installed logger every core log line is dropped, silently: `main`
//! installs it first.

use log::{Level, LevelFilter, Log, Metadata, Record};

use crate::jobs;

pub struct Logger;

static LOGGER: Logger = Logger;

impl Logger {
    /// Installs the logger once per process; a second call does nothing.
    pub fn install() {
        if log::set_logger(&LOGGER).is_ok() {
            log::set_max_level(LevelFilter::Info);
        }
    }
}

impl Log for Logger {
    fn enabled(&self, metadata: &Metadata<'_>) -> bool {
        metadata.level() <= Level::Info
    }

    fn log(&self, record: &Record<'_>) {
        if !self.enabled(record.metadata()) {
            return;
        }
        let word = match record.level() {
            Level::Error => "error",
            Level::Warn => "warning",
            _ => "info",
        };
        let line = format!("{word}: {}", record.args());
        eprintln!("podstage: {line}");
        jobs::to_current_job(&line);
    }

    fn flush(&self) {}
}
