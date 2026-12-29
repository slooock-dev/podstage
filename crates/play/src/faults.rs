//! Faults that repeat with every frame or packet. stderr is the caller's
//! log: the first of each kind is written, the rest counted and summed up
//! at the end.

use std::collections::BTreeMap;

#[derive(Debug, Default)]
pub struct Faults(BTreeMap<&'static str, u64>);

impl Faults {
    /// The line to write for this fault: only the first of its `kind`.
    pub fn first(&mut self, kind: &'static str, detail: &str) -> Option<String> {
        let n = self.0.entry(kind).or_default();
        *n += 1;
        (*n == 1).then(|| format!("podstage-play: {kind}: {detail}"))
    }

    pub fn note(&mut self, kind: &'static str, detail: &str) {
        if let Some(line) = self.first(kind, detail) {
            eprintln!("{line}");
        }
    }

    /// One line for each kind that came more than once.
    pub fn summary(&self) -> Vec<String> {
        self.0
            .iter()
            .filter(|(_, n)| **n > 1)
            .map(|(kind, n)| format!("podstage-play: {kind}: {n} times"))
            .collect()
    }
}

impl Drop for Faults {
    fn drop(&mut self) {
        for line in self.summary() {
            eprintln!("{line}");
        }
    }
}
