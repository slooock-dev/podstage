//! The firewall checks: whether the ports of the head, of every sandbox's
//! block and of the web listener, and mDNS, pass the host firewall.
//!
//! Three checks share one evaluation. `stream-firewall` is the head's two
//! TCP ports and every sandbox's block (TCP -5, 0, 21; UDP 9, 10, 11, 111,
//! 211 from its base), `web-firewall` the web port while LAN access is on,
//! `mdns-firewall` UDP 5353. A port counts as open when a rule opens it for
//! everyone; a service or an application profile is not looked at, which
//! is why the details say "ports".
//!
//! firewalld is asked (`firewall-cmd`), ufw is read: `ufw.conf` for
//! whether it is on, `user.rules` for what it lets in. ufw takes the first
//! rule that matches, so a drop or reject before the allow of a port
//! closes it (R-DOC-04); a rule narrowed by source, destination, interface
//! or rate opens nothing for everyone. A `user.rules` that cannot be read
//! (root-owned on most distributions) falls back to the record podstage
//! keeps of what its own fix opened (`data_dir/ufw-fix.json`), which must
//! cover every current port. So does a firewalld that answers only root:
//! over ssh there is no polkit agent, and it refuses every question.
//!
//! A `firewall-cmd` that gives no answer, a `ufw.conf` that cannot be read:
//! "could not look", never "no firewall".

use std::collections::BTreeSet;
use std::fs;
use std::io;

use podstage_proto::Code;

use super::{Env, Finding, Host, Lan};
use crate::config::{Config, PORT_BASE_DEFAULT, PORT_BLOCK_TCP, PORT_BLOCK_UDP};
use crate::error::{Error, Result};
use crate::run::{Ctx, Outcome};

mod state;

use state::Firewalld;
pub(crate) use state::{
    Read, firewalld_mdns, firewalld_ports, own_ports, running, ufw_on, ufw_single_ports,
};

/// mDNS.
pub(super) const MDNS_PORT: u16 = 5353;

/// The ufw rule of [`MDNS_PORT`], as setup opens it and the uninstall
/// removes it.
pub(crate) const MDNS_RULE: &str = "5353/udp";

/// The places `ufw` may be, below the system root: a regular user's PATH
/// misses the sbin folders.
const UFW_PATHS: [&str; 4] = ["/usr/sbin/ufw", "/sbin/ufw", "/usr/bin/ufw", "/bin/ufw"];

const UFW_CONF: &str = "/etc/ufw/ufw.conf";
const UFW_RULES: &str = "/etc/ufw/user.rules";

/// Which firewall holds the gap.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tool {
    Firewalld,
    Ufw,
}

/// What a firewall fix has to open for one check: ports by protocol, or the
/// mDNS service (`mdns`; its port is UDP 5353).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Gaps {
    pub tool: Tool,
    /// The firewall did not say what is open: everything the check wants,
    /// and what a fix opened is recorded.
    pub unread: bool,
    pub tcp: Vec<u16>,
    pub udp: Vec<u16>,
    pub mdns: bool,
}

/// What the check `id` (`stream-firewall`, `web-firewall`,
/// `mdns-firewall`) finds closed right now. The config's own code when the
/// config is not usable; `Code::NothingToFix` when
/// nothing is, `Code::NoAnswer` when the firewall cannot be read,
/// `Code::NotFound` for another id. Where the firewall cannot be read (a
/// root-only ufw rule list or firewalld, unrecorded), everything the check
/// wants is returned: it cannot be told apart from closed.
pub fn gaps_on(ctx: &Ctx, host: &Host, id: &str) -> Result<Gaps> {
    let scope = match id {
        "stream-firewall" => Scope::Stream,
        "web-firewall" => Scope::Web,
        "mdns-firewall" => Scope::Mdns,
        _ => {
            return Err(Error::new(Code::NotFound, "no such firewall check"));
        }
    };
    let env = Env::new(ctx, host);
    if let Some(code) = env.config_code() {
        return Err(Error::new(code, "the config is not usable"));
    }
    match evaluate(&env, scope).fact {
        Fact::Closed(gaps) => Ok(gaps),
        Fact::Fine => Err(Error::new(Code::NothingToFix, "nothing is closed")),
        Fact::Unknown => Err(Error::new(
            Code::NoAnswer,
            "the firewall could not be looked at",
        )),
    }
}

pub(super) fn stream(env: &Env) -> Finding {
    evaluate(env, Scope::Stream).finding
}

pub(super) fn web(env: &Env) -> Finding {
    evaluate(env, Scope::Web).finding
}

pub(super) fn mdns(env: &Env) -> Finding {
    evaluate(env, Scope::Mdns).finding
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Scope {
    Stream,
    Web,
    Mdns,
}

enum Fact {
    Fine,
    Closed(Gaps),
    Unknown,
}

struct Eval {
    finding: Finding,
    fact: Fact,
}

impl Eval {
    fn fine(finding: Finding) -> Eval {
        Eval {
            finding,
            fact: Fact::Fine,
        }
    }

    fn unknown(finding: Finding) -> Eval {
        Eval {
            finding,
            fact: Fact::Unknown,
        }
    }

    fn closed(finding: Finding, gaps: Gaps) -> Eval {
        Eval {
            finding,
            fact: Fact::Closed(gaps),
        }
    }
}

/// The ports a scope wants open.
#[derive(Default)]
struct Wanted {
    tcp: BTreeSet<u16>,
    udp: BTreeSet<u16>,
}

impl Wanted {
    fn tokens(&self) -> Vec<String> {
        let tcp = self.tcp.iter().map(|p| format!("{p}/tcp"));
        let udp = self.udp.iter().map(|p| format!("{p}/udp"));
        tcp.chain(udp).collect()
    }
}

/// `base + offset` as a port; None outside 1 to 65535.
fn port_at(base: u16, offset: i32) -> Option<u16> {
    u16::try_from(i32::from(base) + offset)
        .ok()
        .filter(|p| *p != 0)
}

/// The bases the head and the sandboxes start at, sorted.
fn bases(cfg: &Config) -> Vec<u16> {
    let mut all: BTreeSet<u16> = cfg.sandboxes.iter().map(|s| s.port_base).collect();
    all.insert(cfg.host.port_base);
    all.into_iter().collect()
}

fn stream_ports(cfg: &Config) -> Wanted {
    let mut wanted = Wanted::default();
    // The head: TCP port_base and port_base - 5.
    wanted.tcp.extend(
        [
            port_at(cfg.host.port_base, 0),
            port_at(cfg.host.port_base, -5),
        ]
        .into_iter()
        .flatten(),
    );
    for sandbox in &cfg.sandboxes {
        let base = sandbox.port_base;
        wanted
            .tcp
            .extend(PORT_BLOCK_TCP.iter().filter_map(|o| port_at(base, *o)));
        wanted
            .udp
            .extend(PORT_BLOCK_UDP.iter().filter_map(|o| port_at(base, *o)));
    }
    wanted
}

fn evaluate(env: &Env, scope: Scope) -> Eval {
    let cfg = match env.config() {
        Ok(cfg) => cfg,
        Err(f) => return Eval::unknown(f),
    };
    let wanted = match scope {
        Scope::Stream => stream_ports(cfg),
        Scope::Web => match env.lan() {
            Ok(Lan::On(port)) => Wanted {
                tcp: BTreeSet::from([port]),
                udp: BTreeSet::new(),
            },
            Ok(Lan::Off(text)) => return Eval::fine(Finding::info(text)),
            Err(f) => return Eval::unknown(f),
        },
        Scope::Mdns => Wanted {
            tcp: BTreeSet::new(),
            udp: BTreeSet::from([MDNS_PORT]),
        },
    };
    let words = Words::of(scope, &wanted, &bases(cfg));
    match Firewalld::of(&env.ask("firewall-cmd", &["--state"])) {
        Firewalld::NoAnswer => {
            return Eval::unknown(Finding::unknown("firewall-cmd gave no answer"));
        }
        Firewalld::Runs => return firewalld(env, scope, &wanted, &words),
        Firewalld::RootOnly => {
            let why = "firewalld is active and answers only root here";
            return unread(env, Tool::Firewalld, scope, &wanted, &words, why);
        }
        Firewalld::Off => {}
    }
    match ufw_enabled(env.host) {
        Err(()) => Eval::unknown(Finding::unknown("the ufw configuration cannot be read")),
        Ok(false) => Eval::fine(Finding::ok(words.no_firewall)),
        Ok(true) => ufw(env, scope, &wanted, &words),
    }
}

/// What a scope says in its details.
struct Words {
    no_firewall: &'static str,
    /// The detail of a cleared scope.
    open: String,
    /// What follows the list of closed ports.
    closed_tail: String,
    /// The subject of "cannot be verified".
    unverifiable: String,
    applied: String,
}

impl Words {
    fn of(scope: Scope, wanted: &Wanted, bases: &[u16]) -> Words {
        match scope {
            Scope::Stream => {
                let mut open = "Moonlight stream ports open".to_owned();
                if bases != [PORT_BASE_DEFAULT] {
                    let list: Vec<String> = bases.iter().map(u16::to_string).collect();
                    open.push_str(&format!(" (base {})", list.join(", ")));
                }
                Words {
                    no_firewall: "no host firewall running (ports unrestricted)",
                    open,
                    closed_tail: ". Moonlight may fail to pair/stream".to_owned(),
                    unverifiable: "the Moonlight ports".to_owned(),
                    applied: "stream ports applied by podstage, not verifiable without root"
                        .to_owned(),
                }
            }
            Scope::Web => {
                let token = wanted.tokens().join(", ");
                Words {
                    no_firewall: "no host firewall running (ports unrestricted)",
                    open: format!("{token} open"),
                    closed_tail: ". Devices on the network cannot reach the web service".to_owned(),
                    unverifiable: token.clone(),
                    applied: format!("{token} applied by podstage, not verifiable without root"),
                }
            }
            Scope::Mdns => Words {
                no_firewall: "no host firewall running",
                open: "mDNS allowed (auto-discovery works)".to_owned(),
                closed_tail: String::new(),
                unverifiable: "mDNS".to_owned(),
                applied: "mDNS applied by podstage, not verifiable without root".to_owned(),
            },
        }
    }
}

fn gaps(tool: Tool, scope: Scope, wanted: &Wanted) -> Gaps {
    Gaps {
        tool,
        unread: false,
        tcp: wanted.tcp.iter().copied().collect(),
        udp: wanted.udp.iter().copied().collect(),
        mdns: scope == Scope::Mdns,
    }
}

/// `closed: 1/tcp, 2/udp` text with its tail for the ports in `missing`.
fn closed_eval(tool: Tool, scope: Scope, words: &Words, missing: &Wanted) -> Eval {
    let prefix = if tool == Tool::Ufw {
        "closed in ufw: "
    } else {
        "closed: "
    };
    let detail = match scope {
        Scope::Mdns if tool == Tool::Ufw => {
            "mDNS blocked by ufw, Moonlight won't auto-discover (add-by-IP still works)".to_owned()
        }
        Scope::Mdns => {
            "mDNS blocked, Moonlight won't auto-discover (add-by-IP still works)".to_owned()
        }
        _ => format!(
            "{prefix}{}{}",
            missing.tokens().join(", "),
            words.closed_tail
        ),
    };
    Eval::closed(Finding::warn(detail), gaps(tool, scope, missing))
}

/// The verdict where the firewall runs and does not say what is open: what
/// the own fix recorded stands in, when it covers everything wanted.
fn unread(env: &Env, tool: Tool, scope: Scope, wanted: &Wanted, words: &Words, why: &str) -> Eval {
    if recorded(env, scope, wanted) {
        return Eval::fine(Finding::ok(words.applied.clone()));
    }
    let detail = format!("{why}, so {} cannot be verified", words.unverifiable);
    let gaps = Gaps {
        unread: true,
        ..gaps(tool, scope, wanted)
    };
    Eval::closed(Finding::warn(detail), gaps)
}

fn firewalld(env: &Env, scope: Scope, wanted: &Wanted, words: &Words) -> Eval {
    if scope == Scope::Mdns {
        return match env.ask("firewall-cmd", &["--query-service=mdns"]) {
            Outcome::NoAnswer => Eval::unknown(Finding::unknown("firewall-cmd gave no answer")),
            Outcome::NotFound => Eval::unknown(Finding::unknown("firewall-cmd is not installed")),
            Outcome::Ran { status: 0, out, .. } if out.trim().ends_with("yes") => {
                Eval::fine(Finding::ok(words.open.clone()))
            }
            Outcome::Ran { .. } => closed_eval(Tool::Firewalld, scope, words, wanted),
        };
    }
    let out = match env.ask("firewall-cmd", &["--list-ports"]) {
        Outcome::NoAnswer => return Eval::unknown(Finding::unknown("firewall-cmd gave no answer")),
        Outcome::NotFound => {
            return Eval::unknown(Finding::unknown("firewall-cmd is not installed"));
        }
        Outcome::Ran { status: 0, out, .. } => out,
        Outcome::Ran { out, err, .. } => {
            let said = env.said(&format!("{out}{err}"));
            let detail = format!("cannot query firewalld ({said})");
            return Eval::closed(Finding::warn(detail), gaps(Tool::Firewalld, scope, wanted));
        }
    };
    let open = parse_ranges(&out);
    let missing = Wanted {
        tcp: wanted
            .tcp
            .iter()
            .copied()
            .filter(|p| !open.covers("tcp", *p))
            .collect(),
        udp: wanted
            .udp
            .iter()
            .copied()
            .filter(|p| !open.covers("udp", *p))
            .collect(),
    };
    if missing.tcp.is_empty() && missing.udp.is_empty() {
        Eval::fine(Finding::ok(words.open.clone()))
    } else {
        closed_eval(Tool::Firewalld, scope, words, &missing)
    }
}

/// Port spans by protocol, as `firewall-cmd --list-ports` writes them:
/// `47989/tcp`, `1025-65535/udp`.
#[derive(Default)]
struct Spans {
    tcp: Vec<(u16, u16)>,
    udp: Vec<(u16, u16)>,
}

impl Spans {
    fn covers(&self, proto: &str, port: u16) -> bool {
        let spans = if proto == "tcp" { &self.tcp } else { &self.udp };
        spans.iter().any(|(lo, hi)| (*lo..=*hi).contains(&port))
    }
}

fn parse_ranges(out: &str) -> Spans {
    let mut spans = Spans::default();
    for token in out.split_whitespace() {
        let Some((range, proto)) = token.split_once('/') else {
            continue;
        };
        let (lo, hi) = range.split_once('-').unwrap_or((range, range));
        let (Ok(lo), Ok(hi)) = (lo.parse::<u16>(), hi.parse::<u16>()) else {
            continue;
        };
        match proto {
            "tcp" => spans.tcp.push((lo, hi)),
            "udp" => spans.udp.push((lo, hi)),
            _ => {}
        }
    }
    spans
}

/// ufw is on: installed (one of [`UFW_PATHS`]) and `ENABLED=yes` in its
/// config. `Err` when the config exists but cannot be read.
fn ufw_enabled(host: &Host) -> std::result::Result<bool, ()> {
    if !UFW_PATHS.iter().any(|p| host.path(p).exists()) {
        return Ok(false);
    }
    match fs::read_to_string(host.path(UFW_CONF)) {
        Ok(text) => Ok(text.lines().any(|line| {
            let line = line.trim();
            line.split_once('=').is_some_and(|(key, value)| {
                key.trim().eq_ignore_ascii_case("ENABLED")
                    && value
                        .trim()
                        .trim_matches(['"', '\''])
                        .eq_ignore_ascii_case("yes")
            })
        })),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(_) => Err(()),
    }
}

/// One `ufw-user-input` rule that applies to everyone.
struct UfwRule {
    proto: String,
    spans: Vec<(u16, u16)>,
    accept: bool,
}

/// The rules of `user.rules` in file order that can decide a port: an
/// `ACCEPT`, `DROP` or `REJECT` on `tcp` or `udp` with destination ports,
/// not narrowed by source, destination, interface or rate.
fn parse_ufw(text: &str) -> Vec<UfwRule> {
    let mut rules = Vec::new();
    for line in text.lines() {
        if !line.starts_with("-A ufw-user-input") {
            continue;
        }
        let words: Vec<&str> = line.split_whitespace().collect();
        let narrowed = words.iter().any(|w| {
            matches!(
                *w,
                "-s" | "-d" | "-i" | "-o" | "--in-interface" | "--out-interface"
            )
        }) || words.windows(2).any(|w| w == ["-m", "limit"]);
        if narrowed {
            continue;
        }
        let after = |flag: &str| -> Option<&str> {
            words
                .iter()
                .position(|w| *w == flag)
                .and_then(|i| words.get(i + 1))
                .copied()
        };
        let accept = match after("-j") {
            Some("ACCEPT") => true,
            Some("DROP" | "REJECT") => false,
            _ => continue,
        };
        let Some(proto) = after("-p").filter(|p| matches!(*p, "tcp" | "udp")) else {
            continue;
        };
        let Some(ports) = after("--dport").or_else(|| after("--dports")) else {
            continue;
        };
        let spans: Vec<(u16, u16)> = ports
            .split(',')
            .filter_map(|part| {
                let (lo, hi) = part.split_once(':').unwrap_or((part, part));
                Some((lo.parse().ok()?, hi.parse().ok()?))
            })
            .collect();
        rules.push(UfwRule {
            proto: proto.to_owned(),
            spans,
            accept,
        });
    }
    rules
}

/// ufw's first match for `port`: open only when an allow comes before any
/// drop or reject that covers it.
fn ufw_open(rules: &[UfwRule], proto: &str, port: u16) -> bool {
    rules
        .iter()
        .find(|r| r.proto == proto && r.spans.iter().any(|(lo, hi)| (*lo..=*hi).contains(&port)))
        .is_some_and(|r| r.accept)
}

/// What podstage's own firewall fixes recorded, `data_dir/ufw-fix.json`: per
/// check name a list of `port/proto`, `true` for mDNS. Anything else reads
/// as no record.
fn recorded(env: &Env, scope: Scope, wanted: &Wanted) -> bool {
    let Ok(text) = fs::read_to_string(env.ctx.paths.data_dir.join("ufw-fix.json")) else {
        return false;
    };
    let Ok(serde_json::Value::Object(record)) = serde_json::from_str(&text) else {
        return false;
    };
    let key = match scope {
        Scope::Stream => "stream firewall",
        Scope::Web => "web firewall",
        Scope::Mdns => "mdns firewall",
    };
    match record.get(key) {
        Some(serde_json::Value::Bool(applied)) => scope == Scope::Mdns && *applied,
        Some(serde_json::Value::Array(list)) if scope != Scope::Mdns => {
            let have: BTreeSet<&str> = list.iter().filter_map(|v| v.as_str()).collect();
            wanted.tokens().iter().all(|t| have.contains(t.as_str()))
        }
        _ => false,
    }
}

fn ufw(env: &Env, scope: Scope, wanted: &Wanted, words: &Words) -> Eval {
    let text = match fs::read_to_string(env.host.path(UFW_RULES)) {
        Ok(text) => text,
        // Root-owned on most distributions.
        Err(_) => {
            let why = "ufw is active and its rule list is not readable";
            return unread(env, Tool::Ufw, scope, wanted, words, why);
        }
    };
    let rules = parse_ufw(&text);
    let missing = Wanted {
        tcp: wanted
            .tcp
            .iter()
            .copied()
            .filter(|p| !ufw_open(&rules, "tcp", *p))
            .collect(),
        udp: wanted
            .udp
            .iter()
            .copied()
            .filter(|p| !ufw_open(&rules, "udp", *p))
            .collect(),
    };
    if missing.tcp.is_empty() && missing.udp.is_empty() {
        Eval::fine(Finding::ok(words.open.clone()))
    } else {
        closed_eval(Tool::Ufw, scope, words, &missing)
    }
}
