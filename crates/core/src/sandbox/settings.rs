//! The settings a sandbox takes from a request: their checks, the port
//! block rules and how a patch lands on an entry. A message names what is
//! expected and never repeats the value.

use podstage_proto::Sid;
use podstage_proto::api::{SandboxNew, SandboxPatch, Surface as ApiSurface};

pub use crate::config::ASK;
use crate::config::{
    Config, HEAD_PORTS, PORT_BASE_DEFAULT, PORT_BASES, PORT_BLOCK_TCP, PORT_BLOCK_UDP, Problems,
    SESSION_PORTS, SandboxConfig, Surface, port_block,
};
use crate::podman::calls;
use crate::podman::ports::{Port, Proto};
use crate::run::Ctx;

/// The resolution presets: name, width, height, rate.
pub const PRESETS: [(&str, u32, u32, u32); 5] = [
    ("deck", 1280, 800, 60),
    ("1080p60", 1920, 1080, 60),
    ("1080p120", 1920, 1080, 120),
    ("1440p60", 2560, 1440, 60),
    ("4k60", 3840, 2160, 60),
];

/// The step between automatic port bases, from [`PORT_BASE_DEFAULT`]: a
/// whole block (offsets -5 to 211) apart, rounded up to a hundred.
pub const PORT_BASE_STEP: u16 = 300;

const PREVIEW_MAX: u32 = 300;
const FEC_MIN: i32 = -1;
const FEC_MAX: i32 = 100;
const GRACE_MIN: u32 = 1;
const GRACE_MAX: u32 = 240;
const XKB_MAX: usize = 64;

/// Width, height and rate of a preset or of `WxH` and `WxH@R` (rate 60
/// when left out), each above 0; None for anything else, `ask` included.
pub fn dimensions(spec: &str) -> Option<(u32, u32, u32)> {
    if let Some((_, w, h, r)) = PRESETS.iter().find(|p| p.0 == spec) {
        return Some((*w, *h, *r));
    }
    let (size, rate) = match spec.split_once('@') {
        Some((size, rate)) => (size, Some(rate)),
        None => (spec, None),
    };
    let (w, h) = size.split_once('x')?;
    let number = |s: &str| {
        let ok = !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
        ok.then(|| s.parse::<u32>().ok())
            .flatten()
            .filter(|n| *n > 0)
    };
    let rate = match rate {
        Some(r) => number(r)?,
        None => 60,
    };
    Some((number(w)?, number(h)?, rate))
}

/// The path and whether it mounts writable, for one `extra_mounts` entry:
/// `/path` mounts read-only as an overlay, `/path:rw` writable. The path
/// is absolute or a `~` form; it holds no `:` or `,` (podman's `-v`
/// separators) and no control character. None for anything else.
pub fn extra_mount(entry: &str) -> Option<(&str, bool)> {
    let (path, writable) = match entry.strip_suffix(":rw") {
        Some(path) => (path, true),
        None => (entry, false),
    };
    let form = path.starts_with('/') || path == "~" || path.starts_with("~/");
    let clean = !path.contains([':', ',']) && !path.chars().any(char::is_control);
    let climbs = path.starts_with('~') && path.split('/').any(|p| p == "..");
    (form && clean && !climbs).then_some((path, writable))
}

/// The settings of a new sandbox, as a patch of the defaults.
pub(super) fn of_new(new: &SandboxNew) -> SandboxPatch {
    SandboxPatch {
        resolution: new.resolution.clone(),
        dynamic_resolution: new.dynamic_resolution,
        port_base: new.port_base,
        apps: new.apps.clone(),
        preview_interval_s: new.preview_interval_s,
        extra_mounts: new.extra_mounts.clone(),
        library_rw: new.library_rw,
        steam: new.steam,
        surface: new.surface,
        fec_percent: new.fec_percent,
        keyboard_layout: new.keyboard_layout.clone(),
        keyboard_variant: new.keyboard_variant.clone(),
        disconnect_grace_min: new.disconnect_grace_min,
        autostart_app: None,
    }
}

/// The checks of each value on its own; [`check_against`] holds the rules
/// between values and other sandboxes.
pub(super) fn check(p: &SandboxPatch, bad: &mut Problems) {
    if let Some(r) = &p.resolution
        && r != ASK
        && dimensions(r).is_none()
    {
        bad.add(
            "resolution",
            "must be ask, a preset (deck, 1080p60, 1080p120, 1440p60, 4k60) or WxH@R",
        );
    }
    if p.preview_interval_s.is_some_and(|s| s > PREVIEW_MAX) {
        bad.add("preview_interval_s", "must be 0 to 300");
    }
    if p.apps.as_ref().is_some_and(|a| a.contains(&0)) {
        bad.add("apps", "must be Steam app ids above 0");
    }
    if let Some(mounts) = &p.extra_mounts
        && mounts.iter().any(|m| extra_mount(m).is_none())
    {
        bad.add(
            "extra_mounts",
            "each must be an absolute path or a ~ form, optionally with :rw, \
             without , or : inside",
        );
    }
    if p.fec_percent
        .is_some_and(|f| !(FEC_MIN..=FEC_MAX).contains(&f))
    {
        bad.add("fec_percent", "must be -1 to 100");
    }
    for (key, value) in [
        ("keyboard_layout", &p.keyboard_layout),
        ("keyboard_variant", &p.keyboard_variant),
    ] {
        if value.as_deref().is_some_and(|v| !xkb_name(v)) {
            bad.add(key, "must match [A-Za-z0-9_,:()+-]{0,64}");
        }
    }
    if p.disconnect_grace_min
        .is_some_and(|g| !(GRACE_MIN..=GRACE_MAX).contains(&g))
    {
        bad.add("disconnect_grace_min", "must be 1 to 240");
    }
    if p.port_base.is_some_and(|b| !PORT_BASES.contains(&b)) {
        bad.add("port_base", "must be 1024 to 64000");
    }
}

/// The rules between the values of `p` and the entry `sc` it lands on,
/// and between its port block and the rest of `cfg` (`web.port` and
/// every other sandbox's block).
pub(super) fn check_against(
    cfg: &Config,
    sc: &SandboxConfig,
    p: &SandboxPatch,
    bad: &mut Problems,
) {
    let resolution = p.resolution.as_deref().unwrap_or(&sc.resolution);
    if p.dynamic_resolution == Some(true) && resolution == ASK {
        bad.add(
            "dynamic_resolution",
            "a sandbox that asks for its resolution renders at it",
        );
    }
    if p.surface.is_some_and(|s| s != ApiSurface::Podstage) && !p.steam.unwrap_or(sc.steam) {
        bad.add(
            "surface",
            "a sandbox without Steam has only the podstage surface",
        );
    }
    if let Some(Some(app)) = p.autostart_app {
        let apps = p.apps.as_ref().unwrap_or(&sc.apps);
        if app == 0 {
            bad.add("autostart_app", "must be a Steam app id above 0");
        } else if !p.steam.unwrap_or(sc.steam) {
            bad.add(
                "autostart_app",
                "a sandbox without Steam starts no Steam game",
            );
        } else if !apps.is_empty() && !apps.contains(&app) {
            bad.add("autostart_app", "the sandbox does not show this game");
        }
    }
    if let Some(base) = p.port_base
        && PORT_BASES.contains(&base)
        && let Some(problem) = port_problem(cfg, base, &sc.name)
    {
        bad.add("port_base", problem);
    }
}

/// Puts the values of `p` on `sc`.
pub(super) fn apply(sc: &mut SandboxConfig, p: &SandboxPatch) {
    fn set<T: Clone>(slot: &mut T, value: &Option<T>) {
        if let Some(v) = value {
            *slot = v.clone();
        }
    }
    set(&mut sc.resolution, &p.resolution);
    set(&mut sc.dynamic_resolution, &p.dynamic_resolution);
    set(&mut sc.port_base, &p.port_base);
    set(&mut sc.apps, &p.apps);
    set(&mut sc.preview_interval_s, &p.preview_interval_s);
    set(&mut sc.extra_mounts, &p.extra_mounts);
    set(&mut sc.library_rw, &p.library_rw);
    set(&mut sc.steam, &p.steam);
    set(&mut sc.fec_percent, &p.fec_percent);
    set(&mut sc.keyboard_layout, &p.keyboard_layout);
    set(&mut sc.keyboard_variant, &p.keyboard_variant);
    set(&mut sc.disconnect_grace_min, &p.disconnect_grace_min);
    if let Some(surface) = p.surface {
        sc.surface = surface_in(surface);
    }
    if let Some(app) = p.autostart_app {
        sc.autostart_app = app;
        if app.is_some() {
            sc.autostart_game = None;
        }
    }
    // A game the sandbox no longer shows does not start with it.
    sc.autostart_app = sc
        .autostart_app
        .filter(|app| sc.apps.is_empty() || sc.apps.contains(app));
    // As the config settles it: a sandbox that asks is never dynamic.
    if sc.resolution == ASK {
        sc.dynamic_resolution = false;
    }
}

/// The config's surface for the API's.
pub fn surface_in(surface: ApiSurface) -> Surface {
    match surface {
        ApiSurface::Bigpicture => Surface::Bigpicture,
        ApiSurface::Podstage => Surface::Podstage,
        // A request never carries one: it is refused at decoding.
        ApiSurface::Other(_) => Surface::Bigpicture,
    }
}

/// The API's surface for the config's.
pub fn surface_out(surface: Surface) -> ApiSurface {
    match surface {
        Surface::Bigpicture => ApiSurface::Bigpicture,
        Surface::Podstage => ApiSurface::Podstage,
    }
}

/// Why the block of `base` cannot serve sandbox `name`: it holds
/// `web.port`, or it overlaps the block of another sandbox. Ports are
/// compared without their protocol, as `Config::validate` does.
pub(super) fn port_problem(cfg: &Config, base: u16, name: &Sid) -> Option<String> {
    let block = |b: u16| port_block(b).collect::<Vec<_>>();
    let mine = block(base);
    if mine.contains(&i32::from(cfg.web.port)) {
        return Some("its port block holds the web port".to_owned());
    }
    cfg.sandboxes
        .iter()
        .filter(|s| s.name != *name)
        .find(|s| block(s.port_base).iter().any(|p| mine.contains(p)))
        .map(|s| format!("its port block overlaps the one of sandbox {}", s.name))
}

/// The base a new sandbox gets without one: the lowest of
/// `47989 + k * 300` up to 64000 whose block holds no `web.port`, overlaps
/// no sandbox's block, publishes none of the head's ports
/// ([`Config::head_ports`], which the head refuses to start on) and has no
/// port held on this host ([`own_head_ports`] aside). The last is how the
/// head and the sessions of another instance are seen, whose config this one
/// cannot read: a stopped one is not. A hint of this moment, the start probes
/// again.
/// The block of `host.port_base` itself is free for it: the head and the
/// first sandbox share 47989 by design. None when the grid is full.
/// `own` is the answer of `own_head_ports`, asked before: this runs no
/// program and may run under the config lock.
pub fn free_port_base_beside(ctx: &Ctx, cfg: &Config, own: &[Port]) -> Option<u16> {
    let none = Sid::RUNTIME;
    (PORT_BASE_DEFAULT..=*PORT_BASES.end())
        .step_by(usize::from(PORT_BASE_STEP))
        .find(|base| {
            port_problem(cfg, *base, &none).is_none()
                && !publishes_head_port(cfg, *base)
                && !block_ports(*base).any(|p| !own.contains(&p) && held(ctx, p))
        })
}

/// The rule of [`Config::head_ports`] for one block; it holds with the head
/// stopped too.
fn publishes_head_port(cfg: &Config, base: u16) -> bool {
    let head = HEAD_PORTS.map(|o| i32::from(cfg.host.port_base) + o);
    SESSION_PORTS
        .iter()
        .any(|o| head.contains(&(i32::from(base) + o)))
}

/// The TCP ports this instance's running head holds, which rule no block
/// out. podman is asked only when one of them is held; without its answer
/// they count as another program's.
pub(super) fn own_head_ports(ctx: &Ctx, cfg: &Config) -> Vec<Port> {
    let head: Vec<Port> = HEAD_PORTS
        .iter()
        .filter_map(|o| port_at(Proto::Tcp, cfg.host.port_base, *o))
        .collect();
    if !head.iter().any(|p| held(ctx, *p)) {
        return Vec::new();
    }
    match calls::head(ctx) {
        Ok(Some(row)) if row.live() => head,
        Ok(_) => Vec::new(),
        Err(e) => {
            log::warn!("the head's ports count as taken: {}", e.detail);
            Vec::new()
        }
    }
}

/// Every port of the block at `base` with its protocol.
fn block_ports(base: u16) -> impl Iterator<Item = Port> {
    let tcp = PORT_BLOCK_TCP
        .iter()
        .filter_map(move |o| port_at(Proto::Tcp, base, *o));
    let udp = PORT_BLOCK_UDP
        .iter()
        .filter_map(move |o| port_at(Proto::Udp, base, *o));
    tcp.chain(udp)
}

fn port_at(proto: Proto, base: u16, offset: i32) -> Option<Port> {
    let port = u16::try_from(i32::from(base) + offset).ok()?;
    Some(Port { proto, port })
}

/// A probe that cannot make a socket counts as free: the start tells.
fn held(ctx: &Ctx, port: Port) -> bool {
    ctx.procs.port_held(port).unwrap_or_else(|e| {
        log::warn!("port {} not probed: {}", port.port, e.detail);
        false
    })
}

/// An XKB layout or variant name: `[A-Za-z0-9_,:()+-]{0,64}`.
pub(crate) fn xkb_name(value: &str) -> bool {
    value.len() <= XKB_MAX
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_,:()+-".contains(&b))
}
