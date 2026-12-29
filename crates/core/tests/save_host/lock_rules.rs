//! A held prefix lock counts as the game still running: the watcher, a
//! pending resolution and the final reconcile post nothing while it is
//! held; a final pass looks once more after a moment (R-SAV-16, R-SAV-19).

use std::fs::{self, File};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use podstage_core::run::Ctx;
use podstage_core::saves::reconcile::{self, Said, VaultResult};
use podstage_core::saves::watch;
use podstage_core::sys::Clock;
use podstage_testkit::covers;

use crate::bench::*;
use crate::reconcile_rules::{ended_game, messages, roots, write_state};

#[test]
fn test_held_prefix_lock_blocks_post_final_and_pending() {
    covers!("T-SAV-13", "R-SAV-16", "R-SAV-19");
    let b = Bench::new(1);
    let lock = b.root.join("data/locks/0123456789abcdef.lock");
    fs::create_dir_all(lock.parent().unwrap()).unwrap();
    fs::write(&lock, "").unwrap();
    let mut pair = b.pair(0);
    pair.lock = Some(lock.to_string_lossy().into_owned());
    b.set_pairs(&[pair]);
    put(&b.host(0), "a.sav", "1");
    put(&b.sandbox(0), "a.sav", "2");
    b.pre(); // a conflict
    b.runner_gone();
    let mut state = b.state();
    state.pending_resolution = Some("sandbox".into());
    write_state(&b, &state);
    let holder = File::open(&lock).unwrap();
    holder.lock().unwrap();
    let before = b.vault_bytes();
    let mut said = Said::default();
    let first = watch::tick(&b.ctx, &roots(&b), &mut said);
    assert_eq!(
        messages(&first.lines),
        ["pending resolution (sandbox) waits until the game ends"]
    );
    assert!(
        watch::tick(&b.ctx, &roots(&b), &mut said).lines.is_empty(),
        "logged once"
    );
    let out = reconcile::final_pass(&b.ctx, &roots(&b), &[], Duration::from_secs(1)).unwrap();
    assert_eq!(
        messages(&out.lines),
        ["pending resolution (sandbox) waits until the game ends"]
    );
    let after = b.vault_bytes();
    let unchanged = |k: &str| before.get(k) == after.get(k);
    assert!(
        unchanged("state.json") && unchanged("pairs.json"),
        "nothing written"
    );
    assert_eq!(files(&b.host(0)).unwrap(), tree(&[("a.sav", "1")]));
    // Free: the pending choice is applied, the marker posted.
    holder.unlock().unwrap();
    watch::tick(&b.ctx, &roots(&b), &mut said);
    assert_eq!(files(&b.host(0)).unwrap(), tree(&[("a.sav", "2")]));
    let state = b.state();
    assert!(state.pending_resolution.is_none() && state.running.is_none());
}

/// A clock whose first sleep releases `holder`'s lock: a host probe that
/// held the prefix lock for an instant.
struct Releasing {
    inner: Arc<FixClock>,
    holder: Mutex<Option<File>>,
}

impl Clock for Releasing {
    fn now(&self) -> SystemTime {
        self.inner.now()
    }

    fn monotonic(&self) -> Instant {
        self.inner.monotonic()
    }

    fn sleep(&self, d: Duration) {
        if let Some(holder) = self.holder.lock().unwrap().take() {
            holder.unlock().unwrap();
        }
        self.inner.sleep(d);
    }
}

#[test]
fn test_a_final_pass_waits_out_a_prefix_lock_held_for_an_instant() {
    covers!("R-SAV-16", "R-SAV-30");
    let b = Bench::new(1);
    let lock = b.root.join("data/locks/0123456789abcdef.lock");
    fs::create_dir_all(lock.parent().unwrap()).unwrap();
    fs::write(&lock, "").unwrap();
    let mut pair = b.pair(0);
    pair.lock = Some(lock.to_string_lossy().into_owned());
    b.set_pairs(&[pair]);
    ended_game(&b);
    let holder = File::open(&lock).unwrap();
    holder.lock().unwrap();
    let ctx = Ctx {
        clock: Arc::new(Releasing {
            inner: b.clock.clone(),
            holder: Mutex::new(Some(holder)),
        }),
        ..b.ctx.clone()
    };
    let out = reconcile::final_pass(&ctx, &roots(&b), &[], Duration::from_secs(1)).unwrap();
    assert_eq!(out.results, [VaultResult::synced(&b.vault_dir())]);
    assert_eq!(files(&b.host(0)).unwrap(), tree(&[("a.sav", "two")]));
}

#[test]
fn test_a_held_prefix_lock_reports_the_vault_failed() {
    covers!("R-SAV-16", "R-SAV-30");
    let b = Bench::new(1);
    let lock = b.root.join("data/locks/0123456789abcdef.lock");
    fs::create_dir_all(lock.parent().unwrap()).unwrap();
    fs::write(&lock, "").unwrap();
    let mut pair = b.pair(0);
    pair.lock = Some(lock.to_string_lossy().into_owned());
    b.set_pairs(&[pair]);
    ended_game(&b);
    let holder = File::open(&lock).unwrap();
    holder.lock().unwrap();
    let out = reconcile::final_pass(&b.ctx, &roots(&b), &[], Duration::from_secs(1)).unwrap();
    assert_eq!(out.results.len(), 1);
    assert!(!out.results[0].synced, "{:?}", out.results);
    let why = out.results[0].why.clone().unwrap();
    assert!(why.contains("not posted"), "{why}");
    holder.unlock().unwrap();
}
