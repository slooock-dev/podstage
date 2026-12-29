//! The audio jitter buffer on synthetic arrival timelines: the host sends a
//! 5 ms packet every 5 ms, the network holds some back, and the device pulls
//! a chunk whenever it needs one.

use std::time::Duration;

use podstage_play::jitter::Jitter;
use podstage_testkit::covers;

const RATE: u32 = 48_000;
/// Samples per channel and microsecond are 48 per 1000.
const PACKET_US: u64 = 5_000;
/// Device chunks: the 512 frames the sink asks for and SDL's default of 1024.
const CHUNKS_US: [u64; 2] = [10_667, 21_333];
const SEC: u64 = 1_000_000;

fn frames(us: u64) -> usize {
    (us * u64::from(RATE) / 1_000_000) as usize
}

/// The most delay on a clean network: a longer device chunk needs more.
fn clean_ms(chunk: u64) -> u64 {
    if chunk <= 10_667 { 70 } else { 78 }
}

fn ms(d: Duration) -> u64 {
    d.as_millis() as u64
}

/// One stereo run; times in microseconds.
struct Run {
    /// Arrival of each packet, ascending.
    arrivals: Vec<u64>,
    chunk: u64,
    end: u64,
}

/// What the device heard: one entry per pull.
struct Pull {
    at: u64,
    /// Buffered before the pull.
    level: u64,
    target: u64,
    silent_us: u64,
    /// Frames the buffer removed (positive) or added beside the chunk.
    cut: i64,
    /// Frames that left the buffer.
    gone: usize,
}

struct Heard {
    pulls: Vec<Pull>,
    /// What the device got, one channel.
    out: Vec<i16>,
}

impl Heard {
    fn silent_ms(&self, from: u64, to: u64) -> u64 {
        self.between(from, to).map(|p| p.silent_us).sum::<u64>() / 1000
    }

    fn between(&self, from: u64, to: u64) -> impl Iterator<Item = &Pull> {
        self.pulls.iter().filter(move |p| p.at >= from && p.at < to)
    }

    /// The largest step between neighbouring samples from `from` on.
    fn largest_step(&self, from: u64) -> i32 {
        self.out[frames(from)..]
            .windows(2)
            .map(|w| (i32::from(w[1]) - i32::from(w[0])).abs())
            .max()
            .unwrap_or(0)
    }

    /// The highest level of the second before `at`, in milliseconds: what
    /// the sound is behind once the network has caught up.
    fn delay_ms(&self, at: u64) -> u64 {
        self.between(at - SEC, at)
            .map(|p| p.level)
            .max()
            .unwrap_or(0)
            / 1000
    }

    /// Drift correction removes or adds a few ms at a time.
    fn assert_gentle(&self) {
        for p in &self.pulls {
            assert!(
                // One frame of rounding in the levels.
                p.cut.unsigned_abs() as usize <= frames(10_000) + 1,
                "{} frames changed at once at {} us",
                p.cut,
                p.at
            );
        }
    }
}

/// Packets sent every 5 ms until `end`, each arriving when `held` says: it
/// gets the send time and returns the arrival; order is kept.
fn arrivals(end: u64, held: impl Fn(u64) -> u64) -> Vec<u64> {
    let mut last = 0;
    (0..end / PACKET_US)
        .map(|i| {
            last = held(i * PACKET_US).max(last);
            last
        })
        .collect()
}

/// The network stops for `len` from `from`: everything sent meanwhile
/// arrives at its end.
fn stall(sent: u64, from: u64, len: u64) -> u64 {
    if sent > from && sent < from + len {
        from + len
    } else {
        sent
    }
}

fn play(run: &Run) -> Heard {
    play_signal(run, |_| 1000)
}

/// `signal`: the host's sample at a frame of the stream.
fn play_signal(run: &Run, signal: impl Fn(usize) -> i16) -> Heard {
    let mut j = Jitter::new(RATE, 2);
    let mut packet = vec![0i16; frames(PACKET_US) * 2];
    let mut out = vec![0i16; frames(run.chunk) * 2];
    let (mut next, mut heard, mut all) = (0, Vec::new(), Vec::new());
    let mut at = run.chunk;
    while at < run.end {
        while let Some(&a) = run.arrivals.get(next)
            && a <= at
        {
            for (i, frame) in packet.as_chunks_mut::<2>().0.iter_mut().enumerate() {
                frame.fill(signal(next * frames(PACKET_US) + i));
            }
            j.push(Duration::from_micros(a), &packet);
            next += 1;
        }
        let before = j.buffered();
        j.pull(&mut out);
        let after = j.buffered();
        // Silence is zeros in a row: a tone crosses zero one frame at a time.
        let left: Vec<i16> = out.iter().step_by(2).copied().collect();
        let zero = |i: usize| left.get(i) == Some(&0);
        let silent = (0..left.len())
            .filter(|&i| zero(i) && (zero(i + 1) || (i > 0 && zero(i - 1))))
            .count();
        let audio = left.len() - silent;
        let gone = (before - after).as_micros() as u64;
        all.extend(out.iter().step_by(2));
        heard.push(Pull {
            at,
            level: before.as_micros() as u64,
            target: j.target().as_micros() as u64,
            silent_us: silent as u64 * 1_000_000 / u64::from(RATE),
            cut: (gone * u64::from(RATE) / 1_000_000) as i64 - audio as i64,
            gone: frames(gone),
        });
        at += run.chunk;
    }
    Heard {
        pulls: heard,
        out: all,
    }
}

#[test]
fn a_clean_network_holds_about_60_ms_and_plays_without_gaps() {
    covers!("F-PLY-11");
    for chunk in CHUNKS_US {
        let end = 30 * SEC;
        let h = play(&Run {
            arrivals: arrivals(end, |t| t),
            chunk,
            end,
        });
        assert_eq!(h.silent_ms(SEC, end), 0, "chunk {chunk}");
        // The first fill overshoots by up to a chunk and drains off.
        for p in h.between(5 * SEC, end) {
            let level = p.level / 1000;
            assert!((35..=clean_ms(chunk)).contains(&level), "{} us", p.level);
        }
        h.assert_gentle();
    }
}

/// Two equal stalls 5 s apart: the second is covered as far as the buffer
/// grows, then the delay returns.
#[test]
fn a_stall_grows_the_buffer_and_a_clean_network_shrinks_it_again() {
    covers!("F-PLY-11");
    // (stall, most silence of the first, most silence of the repeat), ms
    let cases = [
        (150, 135, 0),
        (200, 185, 0),
        (250, 235, 60),
        (330, 315, 140),
    ];
    for chunk in CHUNKS_US {
        for (len, first, again) in cases {
            let (a, b, end) = (5 * SEC, 10 * SEC, 75 * SEC);
            let h = play(&Run {
                arrivals: arrivals(end, |t| stall(stall(t, a, len * 1000), b, len * 1000)),
                chunk,
                end,
            });
            let what = format!("{len} ms, chunk {chunk}");
            assert!(h.silent_ms(a, b) <= first, "{what}: {}", h.silent_ms(a, b));
            assert!(
                h.silent_ms(b, 15 * SEC) <= again,
                "{what}: {}",
                h.silent_ms(b, 15 * SEC)
            );
            assert_eq!(h.silent_ms(15 * SEC, end), 0, "{what}: draining");
            assert_eq!(h.silent_ms(SEC, a), 0, "{what}");
            // Kept up while the stall is recent, then back.
            let held = h.delay_ms(25 * SEC);
            assert!(held >= len.min(200), "{what}: {held} ms held");
            assert!(held <= 235, "{what}: {held} ms held");
            let settled = h.delay_ms(end);
            assert!(
                settled <= clean_ms(chunk),
                "{what}: {settled} ms after a clean minute"
            );
            h.assert_gentle();
        }
    }
}

/// A WLAN scan: 125 ms stalls every 205 ms for 2 s.
#[test]
fn a_scan_episode_is_heard_only_at_its_first_stall() {
    covers!("F-PLY-11");
    for chunk in CHUNKS_US {
        let end = 50 * SEC;
        let h = play(&Run {
            arrivals: arrivals(end, |t| {
                (0..10).fold(t, |t, i| stall(t, 5 * SEC + i * 205_000, 125_000))
            }),
            chunk,
            end,
        });
        let all = h.silent_ms(SEC, end);
        assert!(all <= 120, "chunk {chunk}: {all} ms");
        assert_eq!(h.silent_ms(5 * SEC + 300_000, end), 0, "chunk {chunk}");
        let delay = h.delay_ms(end);
        assert!(delay <= clean_ms(chunk), "chunk {chunk}: {delay}");
        h.assert_gentle();
    }
}

#[test]
fn pauses_and_bursts_up_to_45_ms_are_not_heard() {
    covers!("F-PLY-11");
    for chunk in CHUNKS_US {
        let end = 60 * SEC;
        // The network releases what it has every 10 to 45 ms.
        let mut slots = vec![0];
        let mut seed = 7u64;
        while *slots.last().unwrap() < end + SEC {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            let len = 10_000 + (seed >> 33) % 35_001;
            slots.push(slots.last().unwrap() + len);
        }
        let h = play(&Run {
            arrivals: arrivals(end, |t| slots[slots.partition_point(|&s| s < t)]),
            chunk,
            end,
        });
        assert_eq!(h.silent_ms(SEC, end), 0, "chunk {chunk}");
        // The base target covers these pauses, so they do not raise it.
        for p in h.between(SEC, end) {
            let base = (chunk + 50_000).max(60_000);
            assert!(p.target <= base + 100, "chunk {chunk}: {} us", p.target);
        }
        let delay = h.delay_ms(end);
        assert!(delay <= clean_ms(chunk), "chunk {chunk}: {delay}");
        h.assert_gentle();
    }
}

/// A lost packet comes as a concealed frame once the library gives up on
/// it, with the ones behind it: it fills its own time and grows nothing.
#[test]
fn a_concealed_loss_leaves_no_gap_and_no_delay() {
    covers!("F-PLY-11");
    for chunk in CHUNKS_US {
        let end = 20 * SEC;
        let h = play(&Run {
            arrivals: arrivals(end, |t| stall(t, 5 * SEC, 30_000)),
            chunk,
            end,
        });
        assert_eq!(h.silent_ms(SEC, end), 0, "chunk {chunk}");
        let delay = h.delay_ms(end);
        assert!(delay <= clean_ms(chunk), "chunk {chunk}: {delay}");
        h.assert_gentle();
    }
}

/// The host's clock and the device's differ by up to 0.2 percent.
#[test]
fn clock_drift_neither_adds_delay_nor_runs_dry() {
    covers!("F-PLY-11");
    for chunk in CHUNKS_US {
        for per_mille in [998, 1002] {
            let end = 120 * SEC;
            let h = play(&Run {
                arrivals: arrivals(end, |t| t * per_mille / 1000),
                chunk,
                end,
            });
            // The faster host ends its packets first.
            let until = end * per_mille.min(1000) / 1000;
            let what = format!("{per_mille}, chunk {chunk}");
            assert_eq!(h.silent_ms(SEC, until), 0, "{what}");
            let delay = h.delay_ms(until);
            assert!(
                (45..=clean_ms(chunk)).contains(&delay),
                "{what}: {delay} ms"
            );
            h.assert_gentle();
        }
    }
}

/// A device that stops pulling must not collect sound without end.
#[test]
fn what_no_device_takes_is_bounded() {
    covers!("F-PLY-11");
    let mut j = Jitter::new(RATE, 2);
    let packet = vec![1000i16; frames(PACKET_US) * 2];
    for i in 0..2000 {
        j.push(Duration::from_micros(i * PACKET_US), &packet);
        // More would play that far behind the picture until it had drained.
        assert!(ms(j.buffered()) <= 300, "{:?}", j.buffered());
    }
    assert!(ms(j.target()) <= 225, "{:?}", j.target());
}

/// Under load the stalls go on for longer than the target is held. The ones
/// the grown buffer covers must keep it up, or they are heard again.
#[test]
fn a_sustained_load_holds_the_buffer_up() {
    covers!("F-PLY-11");
    // 150 ms stalls, 1 to 2 s apart, for 40 s from 5 s.
    let mut starts = vec![5 * SEC];
    let mut seed = 11u64;
    while *starts.last().unwrap() < 45 * SEC {
        seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
        starts.push(starts.last().unwrap() + SEC + (seed >> 33) % SEC);
    }
    let last = *starts.last().unwrap();
    for chunk in CHUNKS_US {
        let end = last + 60 * SEC;
        let h = play(&Run {
            arrivals: arrivals(end, |t| starts.iter().fold(t, |t, &s| stall(t, s, 150_000))),
            chunk,
            end,
        });
        assert_eq!(h.silent_ms(6 * SEC, end), 0, "chunk {chunk}");
        for second in 7..last / SEC {
            let held = h.delay_ms(second * SEC);
            assert!(
                (150..=190).contains(&held),
                "chunk {chunk}, {second} s: {held}"
            );
        }
        let settled = h.delay_ms(end);
        assert!(settled <= clean_ms(chunk), "chunk {chunk}: {settled}");
        h.assert_gentle();
    }
}

const LOUD: f64 = 10_000.0;

fn sine(hz: f64) -> impl Fn(usize) -> i16 {
    move |i| (LOUD * (std::f64::consts::TAU * hz * i as f64 / f64::from(RATE)).sin()) as i16
}

/// A tone through many corrections, both ways, keeps its level and gets no
/// step: a splice out of phase notches it, which is heard as ticking.
#[test]
fn corrections_do_not_notch_a_tone() {
    covers!("F-PLY-11");
    for hz in [100.0, 125.0, 440.0, 500.0] {
        for chunk in CHUNKS_US {
            let period = (f64::from(RATE) / hz).ceil() as usize;
            let natural = (LOUD * std::f64::consts::TAU * hz / f64::from(RATE)).ceil() as i32;
            // A drain from 225 ms after a stall, and a slow host.
            let drain = Run {
                arrivals: arrivals(60 * SEC, |t| stall(t, 5 * SEC, 250_000)),
                chunk,
                end: 60 * SEC,
            };
            let slow = Run {
                arrivals: arrivals(60 * SEC, |t| t * 1002 / 1000),
                chunk,
                end: 60 * SEC,
            };
            for (name, run) in [("drain", drain), ("slow host", slow)] {
                let what = format!("{name}, {hz} Hz, chunk {chunk}");
                let h = play_signal(&run, sine(hz));
                assert_eq!(h.silent_ms(7 * SEC, run.end), 0, "{what}");
                let changed = h
                    .between(7 * SEC, run.end)
                    .filter(|p| p.gone.abs_diff(frames(chunk)) > 1)
                    .count();
                assert!(changed >= 5, "{what}: {changed} corrections");
                let quietest = h.out[frames(7 * SEC)..]
                    .chunks_exact(period)
                    .map(|w| w.iter().map(|s| s.unsigned_abs()).max().unwrap_or(0))
                    .min()
                    .unwrap_or(0);
                assert!(f64::from(quietest) >= 0.95 * LOUD, "{what}: {quietest}");
                let step = h.largest_step(7 * SEC);
                assert!(step <= natural * 11 / 10, "{what}: {step} over {natural}");
                h.assert_gentle();
            }
        }
    }
}

/// Where the sound stops and starts again it fades: a hard edge clicks.
#[test]
fn a_heard_gap_fades_out_and_in() {
    covers!("F-PLY-11");
    for chunk in CHUNKS_US {
        for phase in [0, 1_700, 3_300] {
            let run = Run {
                arrivals: arrivals(20 * SEC, |t| stall(t, 5 * SEC + phase, 150_000)),
                chunk,
                end: 20 * SEC,
            };
            let h = play(&run);
            assert!(h.silent_ms(5 * SEC, 6 * SEC) > 0);
            // 1000 over at least 1 ms.
            let step = h.largest_step(0);
            assert!(step <= 21, "chunk {chunk}, {phase}: {step}");
        }
    }
}
