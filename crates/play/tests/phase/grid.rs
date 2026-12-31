//! The refresh of the display, found in the times it names.

use podstage_play::phase::Grid;
use podstage_testkit::covers;

use super::{HZ60, MS, Noise};

/// Refresh times from 1 s on: every `step`th, each up to `late` ns late.
fn times(period: f64, count: usize, step: impl Fn(usize) -> usize, late: f64) -> Vec<u64> {
    let mut noise = Noise(7);
    let mut n = 0;
    (0..count)
        .map(|i| {
            n += step(i);
            (1e9 + n as f64 * period + noise.next() * late) as u64
        })
        .collect()
}

fn period(times: &[u64], nominal: f64) -> Option<f64> {
    Grid::fit(times, nominal).map(|g| g.period_ns)
}

#[test]
fn the_refresh_is_found_in_noisy_times() {
    covers!("F-PLY-12");
    let real = 1e9 / 59.951;
    let close = |found: Option<f64>, off: f64| {
        let found = found.expect("a grid");
        assert!((found - real).abs() < off, "{found} is not {real}");
    };
    close(period(&times(real, 120, |_| 1, 0.0), HZ60), 1.0);
    close(period(&times(real, 120, |_| 1, 1.5 * MS), HZ60), 5_000.0);
    // Every seventh refresh missed; a stream of half the rate.
    let missed = |i: usize| if i % 7 == 6 { 2 } else { 1 };
    close(period(&times(real, 120, missed, 1.0 * MS), HZ60), 5_000.0);
    close(period(&times(real, 60, |_| 2, 1.0 * MS), HZ60), 5_000.0);
    // One callback in ten far too late.
    let mut late = times(real, 120, |_| 1, 0.0);
    for t in late.iter_mut().skip(5).step_by(10) {
        *t += 5_000_000;
    }
    close(period(&late, HZ60), 5_000.0);

    let grid = Grid::fit(&times(real, 120, |_| 1, 0.0), HZ60).expect("a grid");
    let refresh = 1e9 + 200.0 * real;
    let snapped = grid.snap((refresh + 3.0 * MS) as u64) as f64;
    assert!((snapped - refresh).abs() < 1_000.0, "{snapped}");
}

#[test]
fn no_refresh_is_made_up() {
    covers!("F-PLY-12");
    assert_eq!(period(&times(HZ60, 15, |_| 1, 0.0), HZ60), None, "too few");
    assert_eq!(
        period(&times(HZ60, 120, |_| 1, 16.0 * MS), HZ60),
        None,
        "noise"
    );
    // Xwayland's timer while no frame callback comes.
    assert_eq!(period(&times(17.0 * MS, 120, |_| 1, 0.0), HZ60), None);
    // The display runs at another rate than it says.
    assert_eq!(period(&times(1e9 / 48.0, 120, |_| 1, 0.0), HZ60), None);
    assert_eq!(period(&[], HZ60), None);
    assert_eq!(period(&times(HZ60, 120, |_| 1, 0.0), 0.0), None);
}
