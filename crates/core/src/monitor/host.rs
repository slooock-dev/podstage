//! The load of the whole machine and its GPU (F-MON-03), the desktop's
//! own share included: the question is whether the box still has room to
//! encode and stream.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use podstage_proto::api::{GpuLoad, HostLoad};
use serde_json::Value;

use crate::podman::gpu::{self, Vendor};
use crate::run::{Cmd, Ctx, Outcome, Stream};

/// The pause between the two CPU samples.
const CPU_SAMPLE: Duration = Duration::from_millis(400);

const NVIDIA_TIMEOUT: Duration = Duration::from_secs(5);

/// `intel_gpu_top` streams until this ends it.
const INTEL_TIMEOUT: Duration = Duration::from_millis(1200);

/// CPU and RAM of the whole machine and the load of its GPU: whether it
/// still has room to encode, the desktop's own load included.
pub(super) fn load(ctx: &Ctx, root: &Path) -> HostLoad {
    let (ram_used_mb, ram_total_mb) = ram(root);
    let first = cpu(root);
    let cpu_percent = first.and_then(|(busy, total)| {
        ctx.clock.sleep(CPU_SAMPLE);
        let (busy2, total2) = cpu(root)?;
        let total = total2.checked_sub(total).filter(|t| *t > 0)?;
        let busy = busy2.saturating_sub(busy);
        let percent = (busy as f64 * 100.0 / total as f64).clamp(0.0, 100.0);
        Some((percent * 10.0).round() / 10.0)
    });
    let sys = root.join("sys");
    let gpu = match gpu::vendor_at(ctx, &sys) {
        Vendor::Nvidia => nvidia(ctx),
        Vendor::Amd => amd(&sys),
        Vendor::Intel => intel(ctx),
        Vendor::Unknown => None,
    };
    HostLoad {
        cpu_percent,
        ram_used_mb,
        ram_total_mb,
        gpu,
    }
}

/// Busy and total jiffies of the first line of `proc/stat`; idle and
/// iowait count as idle.
fn cpu(root: &Path) -> Option<(u64, u64)> {
    let text = fs::read_to_string(root.join("proc/stat")).ok()?;
    let mut words = text.lines().next()?.split_whitespace();
    if words.next()? != "cpu" {
        return None;
    }
    let fields: Vec<u64> = words.map(str::parse).collect::<Result<_, _>>().ok()?;
    if fields.len() < 4 {
        return None;
    }
    let total: u64 = fields.iter().sum();
    let idle = fields[3] + fields.get(4).copied().unwrap_or(0);
    Some((total.saturating_sub(idle), total))
}

/// Used and total RAM in MiB. Used is MemTotal less MemAvailable: cache
/// that can be given back counts as free.
fn ram(root: &Path) -> (Option<u64>, Option<u64>) {
    let text = fs::read_to_string(root.join("proc/meminfo")).unwrap_or_default();
    let kib = |key: &str| {
        text.lines()
            .find_map(|l| l.strip_prefix(key))
            .and_then(|rest| rest.split_whitespace().next()?.parse::<u64>().ok())
    };
    match (kib("MemTotal:"), kib("MemAvailable:")) {
        (Some(total), Some(free)) if total > 0 => {
            (Some(total.saturating_sub(free) >> 10), Some(total >> 10))
        }
        _ => (None, None),
    }
}

fn nvidia(ctx: &Ctx) -> Option<GpuLoad> {
    let cmd = Cmd::new("nvidia-smi")
        .args([
            "--query-gpu=name,utilization.gpu,memory.used,memory.total,encoder.stats.sessionCount",
            "--format=csv,noheader,nounits",
        ])
        .timeout(NVIDIA_TIMEOUT);
    let Outcome::Ran { status: 0, out, .. } = ctx.run.run(&cmd) else {
        return None;
    };
    let mut parts = out.lines().next()?.split(',').map(str::trim);
    let name = parts.next().filter(|n| !n.is_empty())?.to_owned();
    let mut number = || parts.next().and_then(|p| p.parse::<u64>().ok());
    let percent = number().map(|p| p as f64);
    let vram_used_mb = number();
    let vram_total_mb = number();
    let encoder_sessions = number().and_then(|n| u32::try_from(n).ok());
    Some(GpuLoad {
        name,
        percent,
        vram_used_mb,
        vram_total_mb,
        encoder_sessions,
    })
}

/// The amdgpu sysfs of the first AMD card. Each figure stands alone: some
/// parts report no busy percentage. The driver counts no encoder sessions.
fn amd(sys: &Path) -> Option<GpuLoad> {
    let drm = sys.join("class/drm");
    let mut cards: Vec<(u32, PathBuf)> = fs::read_dir(&drm)
        .ok()?
        .flatten()
        .filter_map(|e| {
            // Connector folders such as `card0-DP-1` are no cards.
            let n = e.file_name().to_str()?.strip_prefix("card")?.parse().ok()?;
            Some((n, e.path().join("device")))
        })
        .collect();
    cards.sort();
    let device = cards.into_iter().map(|(_, d)| d).find(|d| {
        fs::read_to_string(d.join("vendor")).is_ok_and(|v| v.trim().eq_ignore_ascii_case("0x1002"))
    })?;
    let figure = |name: &str| {
        fs::read_to_string(device.join(name))
            .ok()
            .and_then(|t| t.trim().parse::<u64>().ok())
    };
    let busy = figure("gpu_busy_percent");
    let used = figure("mem_info_vram_used");
    let total = figure("mem_info_vram_total");
    if busy.is_none() && used.is_none() && total.is_none() {
        return None;
    }
    Some(GpuLoad {
        name: "AMD GPU".to_owned(),
        percent: busy.map(|p| p as f64),
        vram_used_mb: used.map(|b| b >> 20),
        vram_total_mb: total.map(|b| b >> 20),
        encoder_sessions: None,
    })
}

/// One sample of `intel_gpu_top -J`, which streams until its timeout: the
/// lines it wrote by then are the reading.
fn intel(ctx: &Ctx) -> Option<GpuLoad> {
    let cmd = Cmd::new("intel_gpu_top")
        .args(["-J", "-s", "300"])
        .timeout(INTEL_TIMEOUT);
    let mut text = String::new();
    ctx.run.run_lines(&cmd, &mut |stream, line| {
        if stream == Stream::Out {
            text.push_str(&String::from_utf8_lossy(line));
            text.push('\n');
        }
    });
    let busy = render_busy(&text)?;
    Some(GpuLoad {
        name: "Intel GPU".to_owned(),
        percent: Some(busy),
        vram_used_mb: None,
        vram_total_mb: None,
        encoder_sessions: None,
    })
}

/// The busy share of the render engine in the last complete object of the
/// stream that names one; the first sample is often zero.
fn render_busy(text: &str) -> Option<f64> {
    let mut objects = Vec::new();
    let (mut depth, mut start) = (0usize, 0);
    for (at, c) in text.char_indices() {
        match c {
            '{' => {
                if depth == 0 {
                    start = at;
                }
                depth += 1;
            }
            '}' if depth > 0 => {
                depth -= 1;
                if depth == 0 {
                    objects.push(&text[start..=at]);
                }
            }
            _ => {}
        }
    }
    objects.iter().rev().find_map(|object| {
        let value: Value = serde_json::from_str(object).ok()?;
        let engines = value.get("engines")?.as_object()?;
        engines
            .iter()
            .filter(|(name, _)| name.to_lowercase().starts_with("render"))
            .find_map(|(_, v)| v.get("busy")?.as_f64())
            .map(f64::round)
    })
}
