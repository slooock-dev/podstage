//! Replays the recordings under `tests/golden/saves` (README: "saves"):
//! the input tree below a fresh root `R` (`/fix` spelled `R` in file
//! contents, link targets and path arguments), the calls in order with the
//! held prefix locks held, then the results and the whole expected tree
//! compared with `R` spelled `/fix` again.
//!
//! Files the engine writes carry the clock time in the recording; here they
//! carry the real time of the write, and a file newer than 2020 is read
//! with the recording's clock time. A copy keeps its source's mtime in
//! both. The vault lock is made before the calls when the input has none,
//! as the service makes it before a start (VaultLockFile: "Missing: inside
//! a session an error").

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, UNIX_EPOCH};

use podstage_core::error::{Error, Result as CoreResult};
use podstage_core::paths::Paths;
use podstage_core::run::Ctx;
use podstage_core::saves::engine::{self, Ending};
use podstage_core::saves::vault::Vault;
use podstage_core::sys::{ProcRead, ProcStat, Procs, SystemProcs};
use podstage_proto::Code;
use podstage_testkit::FakeRun;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::bench::FixClock;

/// The recording's clock: `2001-02-03T04:05:06Z`.
const CLOCK: u64 = 981_173_106;

pub fn cases() -> Vec<PathBuf> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/golden/saves");
    let mut out: Vec<PathBuf> = fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.join("case.toml").is_file())
        .collect();
    out.sort();
    out
}

fn json_at(path: &Path) -> Value {
    serde_json::from_slice(&fs::read(path).unwrap_or_else(|e| panic!("{}: {e}", path.display())))
        .unwrap()
}

/// The calls of a case.
pub fn calls(case: &Path) -> Vec<String> {
    json_at(&case.join("input/steps.json"))["calls"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["call"].as_str().unwrap().to_owned())
        .collect()
}

/// `SystemProcs` over the fixture's `/proc`, whose `self` is the engine.
struct FixProcs {
    root: PathBuf,
    inner: SystemProcs,
}

impl Procs for FixProcs {
    fn pids(&self) -> CoreResult<Vec<u32>> {
        self.inner.pids()
    }
    fn stat(&self, pid: u32) -> ProcRead<ProcStat> {
        self.inner.stat(pid)
    }
    fn cmdline(&self, pid: u32) -> ProcRead<Vec<Vec<u8>>> {
        self.inner.cmdline(pid)
    }
    fn environ(&self, pid: u32) -> ProcRead<Vec<(Vec<u8>, Vec<u8>)>> {
        self.inner.environ(pid)
    }
    fn pid_ns(&self, pid: u32) -> ProcRead<u64> {
        if pid != std::process::id() {
            return self.inner.pid_ns(pid);
        }
        match fs::read_link(self.root.join("self/ns/pid")) {
            Ok(t) => t
                .to_str()
                .and_then(|t| t.strip_prefix("pid:[")?.strip_suffix(']')?.parse().ok())
                .map_or(ProcRead::Unknown, ProcRead::Found),
            Err(_) => ProcRead::Gone,
        }
    }
    fn inner_pid(&self, pid: u32) -> ProcRead<u32> {
        self.inner.inner_pid(pid)
    }
    fn uid(&self, pid: u32) -> ProcRead<u32> {
        self.inner.uid(pid)
    }
    fn own_uid(&self) -> u32 {
        self.inner.own_uid()
    }
}

struct Spell {
    root: String,
}

impl Spell {
    fn to_r(&self, s: &str) -> String {
        s.replace("/fix", &self.root)
    }
    fn to_fix(&self, s: &str) -> String {
        s.replace(&self.root, "/fix")
    }
    fn bytes_to_fix(&self, b: &[u8]) -> Vec<u8> {
        match std::str::from_utf8(b) {
            Ok(t) => self.to_fix(t).into_bytes(),
            Err(_) => b.to_vec(),
        }
    }
}

/// Builds `input/tree` below `root`.
fn build(case: &Path, spell: &Spell) {
    let entries = json_at(&case.join("input/tree.json"));
    let mut links = Vec::new();
    for e in entries.as_array().unwrap() {
        let path = PathBuf::from(spell.to_r(e["path"].as_str().unwrap()));
        let mode = |e: &Value| u32::from_str_radix(e["mode"].as_str().unwrap(), 8).unwrap();
        match e["type"].as_str().unwrap() {
            "dir" => {
                fs::create_dir_all(&path).unwrap();
                fs::set_permissions(&path, fs::Permissions::from_mode(mode(e))).unwrap();
            }
            "file" => {
                let rel = e["path"].as_str().unwrap().strip_prefix("/fix/").unwrap();
                let bytes = fs::read(case.join("input/tree").join(rel)).unwrap();
                let bytes = match String::from_utf8(bytes) {
                    Ok(t) => spell.to_r(&t).into_bytes(),
                    Err(e) => e.into_bytes(),
                };
                fs::create_dir_all(path.parent().unwrap()).unwrap();
                fs::write(&path, bytes).unwrap();
                fs::set_permissions(&path, fs::Permissions::from_mode(mode(e))).unwrap();
                let ns = e["mtime_ns"].as_u64().unwrap();
                File::options()
                    .write(true)
                    .open(&path)
                    .unwrap()
                    .set_modified(UNIX_EPOCH + Duration::from_nanos(ns))
                    .unwrap();
            }
            "link" => links.push((path, spell.to_r(e["target"].as_str().unwrap()))),
            other => panic!("unknown entry type {other}"),
        }
    }
    for (path, target) in links {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        symlink(target, &path).unwrap();
    }
}

/// The tree below `root/<top>` for each top folder in `tops`, in the
/// recording's form.
fn listing(root: &Path, tops: &[String], spell: &Spell) -> BTreeMap<String, Value> {
    let mut out = BTreeMap::new();
    for top in tops {
        walk(root, &root.join(top), spell, &mut out);
    }
    out
}

fn walk(root: &Path, path: &Path, spell: &Spell, out: &mut BTreeMap<String, Value>) {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return;
    };
    let name = format!("/fix/{}", path.strip_prefix(root).unwrap().display());
    let mode = format!("{:04o}", meta.permissions().mode() & 0o7777);
    if meta.file_type().is_symlink() {
        let target = spell.to_fix(&fs::read_link(path).unwrap().to_string_lossy());
        out.insert(
            name.clone(),
            json!({"path": name, "type": "link", "target": target}),
        );
    } else if meta.is_dir() {
        out.insert(
            name.clone(),
            json!({"path": name, "type": "dir", "mode": mode}),
        );
        for entry in fs::read_dir(path).unwrap() {
            walk(root, &entry.unwrap().path(), spell, out);
        }
    } else {
        let bytes = spell.bytes_to_fix(&fs::read(path).unwrap());
        let sha: String = Sha256::digest(&bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        let mut mtime = meta.mtime() as i128 * 1_000_000_000 + meta.mtime_nsec() as i128;
        if mtime > 1_577_836_800 * 1_000_000_000 {
            mtime = i128::from(CLOCK) * 1_000_000_000; // written during the replay
        }
        out.insert(
            name.clone(),
            json!({"path": name, "type": "file", "mode": mode, "size": bytes.len(),
                   "sha256": sha, "mtime_ns": mtime as u64}),
        );
    }
}

/// The exception class 0.10 raised for an engine error.
fn class(e: &Error) -> &'static str {
    match e.code {
        Code::Invalid => "ValueError",
        Code::SaveRefused if e.detail.contains("quit") => "GameRunning",
        Code::SaveRefused | Code::NotFound => "FileNotFoundError",
        _ => "unexpected",
    }
}

/// The differences of the vault's `state.json` and `log.txt` from what the
/// recording expects with deviation `d` applied: the state compared as
/// JSON, the log line by line.
fn deviating_files(
    case: &Path,
    d: &Deviation,
    vault_fix: &str,
    root: &Path,
    spell: &Spell,
) -> Vec<String> {
    let results = json_at(&case.join("expected/result.json"));
    let rel = vault_fix.strip_prefix("/fix/").unwrap();
    let recorded = |name: &str| fs::read(case.join("expected/tree").join(rel).join(name)).unwrap();
    let got = |name: &str| spell.bytes_to_fix(&fs::read(root.join(rel).join(name)).unwrap());
    let mut diffs = Vec::new();
    let want_state = d.state(&recorded("state.json"));
    let got_state: Value = serde_json::from_slice(&got("state.json")).unwrap();
    if got_state != want_state {
        diffs.push(format!("state.json: got {got_state}, want {want_state}"));
    }
    let mut log = String::from_utf8(recorded("log.txt")).unwrap();
    for (i, lines) in d.returned {
        let was: Vec<&str> = results[*i]["returned"]
            .as_array()
            .unwrap()
            .iter()
            .map(|l| l.as_str().unwrap())
            .collect();
        let (was, now) = (was.join("\n") + "\n", lines.join("\n") + "\n");
        assert!(log.contains(&was), "{}: call {i} is not in log.txt", d.case);
        log = log.replacen(&was, &now, 1);
    }
    let got_log = String::from_utf8(got("log.txt")).unwrap();
    if got_log != log {
        diffs.push(format!("log.txt: got {got_log:?}, want {log:?}"));
    }
    diffs
}

/// The entries of tree file `rel` of `case`, by path.
fn entries(case: &Path, rel: &str) -> BTreeMap<String, Value> {
    json_at(&case.join(rel))
        .as_array()
        .unwrap()
        .iter()
        .map(|e| (e["path"].as_str().unwrap().to_owned(), e.clone()))
        .collect()
}

/// The top folder below `/fix` of each path.
fn tops(tree: &BTreeMap<String, Value>) -> BTreeSet<String> {
    tree.keys()
        .filter_map(|p| {
            p.strip_prefix("/fix/")?
                .split('/')
                .next()
                .map(str::to_owned)
        })
        .collect()
}

/// A recording the port answers differently by a rule of its own: a name
/// that is not a regular file or a folder on either side is outside the
/// sync and outside the stored agreed state. Named per recording, with
/// what the port does instead; everything else is compared as recorded.
pub struct Deviation {
    pub case: &'static str,
    /// The names, below the pair's folders, that are outside the sync.
    pub outside: &'static [&'static str],
    /// The lines the port returns for a call, by index, in the
    /// recording's form; the vault's `log.txt` holds them in place of the
    /// recorded ones.
    pub returned: &'static [(usize, &'static [&'static str])],
    /// Paths of the expected tree the port does not make.
    pub absent: &'static [&'static str],
    /// Paths the port leaves as the input had them.
    pub as_input: &'static [&'static str],
}

/// Whether `rel` is `name` or lies below it.
fn at_or_below(rel: &str, name: &str) -> bool {
    rel.strip_prefix(name)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

impl Deviation {
    /// `state.json` as the recording expects it, with the agreed entries
    /// at or below an outside name dropped.
    fn state(&self, recorded: &[u8]) -> Value {
        let mut state: Value = serde_json::from_slice(recorded).unwrap();
        if let Some(pairs) = state["pairs"].as_object_mut() {
            for entry in pairs.values_mut() {
                if let Some(m) = entry["manifest"].as_object_mut() {
                    m.retain(|rel, _| !self.outside.iter().any(|n| at_or_below(rel, n)));
                }
            }
        }
        state
    }

    /// The lines the port returns for call `i` where they differ.
    fn returns(&self, i: usize) -> Option<&'static [&'static str]> {
        self.returned
            .iter()
            .find(|(at, _)| *at == i)
            .map(|(_, lines)| *lines)
    }

    /// Checks the input names each outside name as a link of a pair
    /// folder, so an entry never outlives its recording.
    fn check(&self, input: &BTreeMap<String, Value>) -> Vec<String> {
        self.outside
            .iter()
            .filter(|n| {
                !input.values().any(|e| {
                    e["type"] == "link"
                        && e["path"]
                            .as_str()
                            .unwrap()
                            .ends_with(&format!("/saves-0/{n}"))
                })
            })
            .map(|n| format!("deviation {}: {n} is no link of the input", self.case))
            .collect()
    }
}

/// The service calls of a recording (`status`, `request`, `reconcile`),
/// answered by the service's own code.
pub trait Service {
    /// The answer to call `name` with `args` on the vault folder `vault`;
    /// None for a call that is not one of the service's.
    fn call(&self, ctx: &Ctx, vault: &Path, name: &str, args: &Value) -> Option<CoreResult<Value>>;
    /// The recorded result of call `name` in the form [`Service::call`]
    /// answers.
    fn recorded(&self, name: &str, returned: &Value) -> Value;
}

/// Replays `case`; returns the differences, empty when it matches.
/// `skip` names calls whose result is not compared (read-only calls this
/// task does not build). `first` replays only that many calls and compares
/// the tree with the input: the calls replayed changed nothing.
///
/// The tree is compared below every top folder of the input and the
/// expected tree; a top folder the expected tree does not list (a link's
/// target outside the sides, the fixture's `/proc`) must hold what the
/// input held: a write through a link would land there.
///
/// `dev` names how the port deviates from this recording.
pub fn replay(
    case: &Path,
    skip: &[&str],
    first: Option<usize>,
    dev: Option<&Deviation>,
) -> Vec<String> {
    replay_with(case, skip, first, dev, None)
}

/// [`replay`] with the service calls answered by `service`.
pub fn replay_with(
    case: &Path,
    skip: &[&str],
    first: Option<usize>,
    dev: Option<&Deviation>,
    service: Option<&dyn Service>,
) -> Vec<String> {
    let dir = tempfile::Builder::new()
        .prefix("golden-saves-")
        .tempdir()
        .unwrap();
    let root = dir.path().canonicalize().unwrap();
    let spell = Spell {
        root: root.to_string_lossy().into_owned(),
    };
    build(case, &spell);
    let steps = json_at(&case.join("input/steps.json"));
    let vault_dir = PathBuf::from(spell.to_r(steps["vault"].as_str().unwrap()));
    let made_lock = vault_dir.is_dir() && !vault_dir.join("lock").exists();
    if made_lock {
        fs::write(vault_dir.join("lock"), "").unwrap();
    }
    let proc_root = PathBuf::from(spell.to_r(steps["proc"].as_str().unwrap()));
    let ctx = Ctx {
        paths: Paths::under(&root),
        run: Arc::new(FakeRun::new()),
        procs: Arc::new(FixProcs {
            inner: SystemProcs::at(&proc_root),
            root: proc_root,
        }),
        clock: Arc::new(FixClock::at(CLOCK)),
    };
    let held: Vec<File> = steps["held"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| {
            let f = File::open(spell.to_r(p.as_str().unwrap())).unwrap();
            f.lock().unwrap();
            f
        })
        .collect();
    let pid = u32::try_from(steps["pid"].as_u64().unwrap()).unwrap();
    let game = steps["game"].as_str().unwrap();
    let expected = json_at(&case.join("expected/result.json"));
    let mut diffs = Vec::new();
    let calls = steps["calls"].as_array().unwrap();
    let calls = &calls[..first.unwrap_or(calls.len())];
    for (i, call) in calls.iter().enumerate() {
        let name = call["call"].as_str().unwrap();
        let arg = |k: &str| spell.to_r(call["args"][k].as_str().unwrap());
        let open = || Vault::open(&vault_dir);
        let lines = |o: CoreResult<engine::Outcome>| o.map(|o| json!(o.lines));
        let got: CoreResult<Value> = match name {
            "pre" => open().and_then(|v| lines(engine::pre(&ctx, &v, game, pid))),
            "post" => open().and_then(|v| lines(engine::post(&ctx, &v, Ending::Returned))),
            "resolve" => engine::parse_keep(call["args"]["keep"].as_str().unwrap())
                .and_then(|keep| open().and_then(|v| engine::resolve(&ctx, &v, keep)))
                .map(|_| Value::Null),
            "restore" => open().and_then(|v| lines(engine::restore(&ctx, &v, &arg("snapshot")))),
            "rebase_identities" => engine::rebase(
                &ctx,
                &vault_dir,
                &[(PathBuf::from(arg("old")), PathBuf::from(arg("new")))],
            )
            .map(|()| Value::Null),
            "names_root" => Ok(json!(engine::names_root(&vault_dir, &arg("root")))),
            other if skip.contains(&other) => continue,
            other => match service.and_then(|s| s.call(&ctx, &vault_dir, other, &call["args"])) {
                Some(got) => got,
                None => panic!("{}: call {other} is not replayed", case.display()),
            },
        };
        let want = &expected[i];
        let got = match got {
            Ok(v) => json!({"returned": spell.to_fix(&v.to_string())}),
            Err(e) => json!({"error": class(&e), "message": spell.to_fix(&e.detail)}),
        };
        let want = match (want.get("returned"), dev.and_then(|d| d.returns(i))) {
            (Some(_), Some(lines)) => json!({"returned": json!(lines).to_string()}),
            (Some(v), None) => {
                let v = service.map_or_else(|| v.clone(), |s| s.recorded(name, v));
                json!({"returned": v.to_string()})
            }
            (None, _) => json!({"error": want["error"], "message": want["message"]}),
        };
        if got != want {
            diffs.push(format!("call {i} {name}: got {got}, want {want}"));
        }
    }
    drop(held);
    let input = entries(case, "input/tree.json");
    let expected = entries(case, "expected/tree.json");
    let mut want_tree = match first {
        Some(_) => input.clone(),
        None => expected.clone(),
    };
    let listed = tops(&expected);
    for (path, e) in &input {
        let top = path.strip_prefix("/fix/").and_then(|p| p.split('/').next());
        if top.is_some_and(|t| !listed.contains(t)) {
            want_tree.insert(path.clone(), e.clone());
        }
    }
    let tops: Vec<String> = tops(&input).union(&listed).cloned().collect();
    let got_tree = listing(&root, &tops, &spell);
    if let Some(d) = dev {
        diffs.extend(d.check(&input));
        let vault_fix = spell.to_fix(&vault_dir.to_string_lossy());
        for path in d.absent {
            want_tree.remove(*path);
        }
        for path in d.as_input {
            want_tree.insert((*path).to_owned(), input[*path].clone());
        }
        diffs.extend(deviating_files(case, d, &vault_fix, &root, &spell));
        // The two files are compared above; their entries match by content.
        for name in ["state.json", "log.txt"] {
            let path = format!("{vault_fix}/{name}");
            if let (Some(g), Some(w)) = (got_tree.get(&path), want_tree.get_mut(&path)) {
                for key in ["size", "sha256"] {
                    w[key] = g[key].clone();
                }
            }
        }
    }
    if made_lock && first.is_some() {
        // The lock the harness made, as the service makes it.
        let lock = format!("{}/lock", spell.to_fix(&vault_dir.to_string_lossy()));
        if let Some(e) = got_tree.get(&lock) {
            want_tree.insert(lock, e.clone());
        }
    }
    for path in want_tree
        .keys()
        .chain(got_tree.keys())
        .collect::<BTreeSet<_>>()
    {
        let (g, w) = (got_tree.get(path), want_tree.get(path));
        if g != w {
            diffs.push(format!("{path}: got {g:?}, want {w:?}"));
        }
    }
    if !diffs.is_empty() {
        let state = vault_dir.join("state.json");
        if let Ok(text) = fs::read_to_string(&state) {
            diffs.push(format!("state.json now:\n{}", spell.to_fix(&text)));
        }
    }
    diffs
}
