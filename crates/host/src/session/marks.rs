//! Marks of calls under way in the [`Streamer`](super::Streamer), each
//! cleared when dropped, also when the future that holds it is dropped
//! midway.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use super::lock;

/// [`Streamer::under_way`](super::Streamer::under_way) set until dropped,
/// also when the future of its call is dropped midway: a flag left behind
/// would refuse every later `prepare`. Taken after `busy` and dropped
/// before it, so a `prepare` that waited for `busy` never finds it set.
pub(super) struct UnderWay<'a>(&'a AtomicBool);

impl UnderWay<'_> {
    pub(super) fn set(flag: &AtomicBool) -> UnderWay<'_> {
        flag.store(true, Ordering::Release);
        UnderWay(flag)
    }
}

impl Drop for UnderWay<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

/// One `cancel` in [`Streamer::cancels`](super::Streamer::cancels) until
/// dropped, also when its connection's task is dropped midway: an entry
/// left behind would end every later launch of its device as cancelled.
pub(super) struct Pending<'a> {
    cancels: &'a Mutex<Vec<Option<String>>>,
    device: Option<String>,
}

impl Pending<'_> {
    pub(super) fn count<'a>(
        cancels: &'a Mutex<Vec<Option<String>>>,
        device: Option<&str>,
    ) -> Pending<'a> {
        let device = device.map(str::to_owned);
        lock(cancels).push(device.clone());
        Pending { cancels, device }
    }
}

impl Drop for Pending<'_> {
    fn drop(&mut self) {
        let mut all = lock(self.cancels);
        if let Some(at) = all.iter().position(|c| *c == self.device) {
            all.swap_remove(at);
        }
    }
}
