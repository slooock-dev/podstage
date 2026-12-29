//! The stand-in on a thread of the test.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use podstage_proto::host::{BrowserPrepareRequest, PrepareRequest, SOCKET};

use super::{End, Options, POLL, Records, lock, serve};
use crate::wait;

/// The stand-in on a thread of the test: bound once [`Streamer::start`]
/// returns, stopped and joined on drop.
pub struct Streamer {
    stop: Arc<AtomicBool>,
    records: Records,
    handle: Option<JoinHandle<Result<End, String>>>,
}

impl Streamer {
    /// Starts it and returns once this run bound the socket
    /// ([`Records::bound`]); fails the test when it cannot bind. A socket
    /// at the path tells nothing: a streamer before this one may still
    /// listen there, and a request sent then reaches that one.
    pub fn start(opts: Options) -> Streamer {
        let stop = Arc::new(AtomicBool::new(false));
        let records = Records::default();
        let socket = opts.share.join(SOCKET);
        let handle = {
            let (stop, records) = (stop.clone(), records.clone());
            thread::spawn(move || serve(&opts, &stop, &records))
        };
        let deadline = wait::deadline();
        while !records.bound.load(Ordering::SeqCst) {
            if handle.is_finished() || Instant::now() >= deadline {
                // Stopped before the join: a run whose socket went away
                // would otherwise serve on and the join wait forever.
                stop.store(true, Ordering::SeqCst);
                let why = match handle.join() {
                    Ok(Err(e)) => e,
                    _ => format!("{} was not bound", socket.display()),
                };
                crate::fail(format!("fake streamer: {why}"));
            }
            thread::sleep(POLL);
        }
        Streamer {
            stop,
            records,
            handle: Some(handle),
        }
    }

    /// The type of each request so far, in arrival order.
    pub fn requests(&self) -> Vec<String> {
        self.records
            .log
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// The peer pid of each connection so far.
    pub fn peers(&self) -> Vec<u32> {
        self.records
            .peers
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Every `prepare` so far, keys included.
    pub fn prepares(&self) -> Vec<PrepareRequest> {
        self.records
            .prepares
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Every `browser.prepare` so far.
    pub fn browsers(&self) -> Vec<BrowserPrepareRequest> {
        lock(&self.records.browsers).clone()
    }

    /// The device each `cancel` so far named, None for one naming none.
    pub fn cancels(&self) -> Vec<Option<String>> {
        lock(&self.records.cancels).clone()
    }

    /// Whether the run ended (a `stop` was answered, or `die_after` passed).
    pub fn ended(&self) -> bool {
        self.handle.as_ref().is_none_or(JoinHandle::is_finished)
    }

    /// Waits up to `wait` for the run to end; its end, None while it runs.
    pub fn wait(&mut self, wait: Duration) -> Option<End> {
        let deadline = Instant::now() + wait;
        while !self.ended() && Instant::now() < deadline {
            thread::sleep(POLL);
        }
        if !self.ended() {
            return None;
        }
        match self.handle.take()?.join() {
            Ok(Ok(end)) => Some(end),
            Ok(Err(e)) => crate::fail(format!("fake streamer: {e}")),
            Err(_) => crate::fail("fake streamer: its thread panicked"),
        }
    }
}

impl Drop for Streamer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}
