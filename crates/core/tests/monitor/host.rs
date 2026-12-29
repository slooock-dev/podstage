//! The host's load (F-MON-03).

use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use podstage_core::config::Surface;
use podstage_core::monitor::Monitor;
use podstage_core::run::{Cmd, Outcome, Runner, Stream};
use podstage_core::sys::Clock;
use podstage_testkit::covers;

use super::scene::{NOW, put, scene};

/// A clock whose sleep lets the CPU counters move.
struct BusyClock {
    stat: PathBuf,
    now: SystemTime,
    base: Instant,
}

impl Clock for BusyClock {
    fn now(&self) -> SystemTime {
        self.now
    }

    fn monotonic(&self) -> Instant {
        self.base
    }

    fn sleep(&self, d: Duration) {
        assert_eq!(d, Duration::from_millis(400));
        // 300 busy and 100 idle plus iowait jiffies since the first read.
        fs::write(&self.stat, "cpu 400 0 0 950 50 0 0\n").unwrap();
    }
}

#[test]
fn test_host_load_of_the_machine_and_an_amd_card() {
    covers!("F-MON-03");
    let mut s = scene();
    s.running("stream-a", Surface::Podstage, 1);
    s.ctx.clock = Arc::new(BusyClock {
        stat: s.root().join("proc/stat"),
        now: UNIX_EPOCH + Duration::from_secs(NOW),
        base: Instant::now(),
    });
    let drm = s.root().join("sys/class/drm");
    put(&drm.join("card0/device/vendor"), b"0x8086\n");
    put(&drm.join("card1-DP-1/status"), b"connected\n");
    put(&drm.join("card1/device/vendor"), b"0x1002\n");
    put(&drm.join("card1/device/gpu_busy_percent"), b"37\n");
    put(
        &drm.join("card1/device/mem_info_vram_used"),
        b"2147483648\n",
    );
    put(
        &drm.join("card1/device/mem_info_vram_total"),
        b"8589934592\n",
    );
    let mut m = Monitor::at(&s.root());
    let load = s.snap(&mut m).load.unwrap();
    assert_eq!(load.cpu_percent, Some(75.0));
    assert_eq!(load.ram_total_mb, Some(16384));
    assert_eq!(load.ram_used_mb, Some(12288));
    let gpu = load.gpu.unwrap();
    assert_eq!(gpu.name, "AMD GPU");
    assert_eq!(gpu.percent, Some(37.0));
    assert_eq!(gpu.vram_used_mb, Some(2048));
    assert_eq!(gpu.vram_total_mb, Some(8192));
    assert_eq!(gpu.encoder_sessions, None);
}

#[test]
fn test_host_load_of_an_nvidia_card() {
    covers!("F-MON-03");
    let mut s = scene();
    s.ctx.paths.gpu_vendor_override = Some("nvidia".to_owned());
    s.running("stream-a", Surface::Podstage, 1);
    s.w.run()
        .on("nvidia-smi", [] as [&str; 0])
        .ok("Example GPU, 12, 1000, 8192, 1\n");
    let mut m = Monitor::at(&s.root());
    let gpu = s.snap(&mut m).load.unwrap().gpu.unwrap();
    assert_eq!(gpu.name, "Example GPU");
    assert_eq!(gpu.percent, Some(12.0));
    assert_eq!(gpu.vram_used_mb, Some(1000));
    assert_eq!(gpu.vram_total_mb, Some(8192));
    assert_eq!(gpu.encoder_sessions, Some(1));
    let call =
        s.w.run()
            .calls()
            .into_iter()
            .find(|c| c.program == "nvidia-smi")
            .unwrap();
    assert!(
        call.display().contains(
            "--query-gpu=name,utilization.gpu,memory.used,memory.total,encoder.stats.sessionCount"
        ),
        "{}",
        call.display()
    );
}

/// `intel_gpu_top` streams until the timeout ends it; everything else goes
/// to `inner`.
struct Streaming {
    inner: Arc<dyn Runner>,
}

impl Runner for Streaming {
    fn run_lines(&self, cmd: &Cmd, on_line: &mut dyn FnMut(Stream, &[u8])) -> Outcome {
        if cmd.program != "intel_gpu_top" {
            return self.inner.run_lines(cmd, on_line);
        }
        assert_eq!(cmd.args, ["-J", "-s", "300"]);
        assert_eq!(cmd.timeout, Duration::from_millis(1200));
        for line in [
            "[",
            r#"{"engines":{"Render/3D/0":{"busy":0.0}}},"#,
            r#"{"engines":{"Video/0":{"busy":9},"#,
            r#""Render/3D/0":{"busy":41.6}}},"#,
            r#"{"engines":{"Render/3D/0":{"bu"#,
        ] {
            on_line(Stream::Out, line.as_bytes());
        }
        Outcome::NoAnswer
    }

    fn spawn_detached(&self, cmd: &Cmd) -> podstage_core::error::Result<u32> {
        self.inner.spawn_detached(cmd)
    }
}

#[test]
fn test_intel_load_is_the_last_complete_sample_at_the_timeout() {
    covers!("F-MON-03");
    let mut s = scene();
    s.ctx.paths.gpu_vendor_override = Some("intel".to_owned());
    s.running("stream-a", Surface::Podstage, 1);
    s.ctx.run = Arc::new(Streaming {
        inner: s.ctx.run.clone(),
    });
    let mut m = Monitor::at(&s.root());
    let gpu = s.snap(&mut m).load.unwrap().gpu.unwrap();
    assert_eq!((gpu.name.as_str(), gpu.percent), ("Intel GPU", Some(42.0)));
}
