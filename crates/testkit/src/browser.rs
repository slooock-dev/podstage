//! Headless Chromium for the web tests, the one place that starts it.
//!
//! Two ways to drive a page: [`dump_dom`] loads an address under virtual
//! time and returns the rendered document; [`Browser`] drives live pages
//! over the DevTools protocol. The protocol runs over
//! `--remote-debugging-pipe` (NUL-ended JSON on fd 3 and 4), which needs no
//! port and no websocket; a shell maps the two fds onto the pipes of
//! stdin and stdout, so no `unsafe` is needed to pass them.
//!
//! Only the development image is sure to have Chromium. Without it a test
//! prints `SKIPPED: no Chromium` and returns ([`present`], [`open`]);
//! `PODSTAGE_REQUIRE_BROWSER=1`, which `tools/gate.sh` sets, makes that a
//! failure, so a gate that lost its browser does not pass silently.
//!
//! One Chromium runs at a time in a test binary: several at once run past
//! the container's process limit and die without a document.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Child, ChildStderr, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tempfile::TempDir;

use crate::{fail, lock, must};

mod page;

pub use page::Page;

static CHROMIUM: Mutex<()> = Mutex::new(());

/// The longest a command or a condition on a page may take.
const WAIT: Duration = crate::wait::LIVENESS;
/// The error of a call to a page that closed before it answered.
const CLOSED: &str = "the page closed";

/// The longest one [`dump_dom`] may take.
const DUMP_WAIT: Duration = Duration::from_secs(60);

const STDERR_LINES: usize = 5;

const PROGRAM: &str = "chromium";

const FLAGS: [&str; 7] = [
    "--headless",
    "--no-sandbox",
    "--disable-gpu",
    "--disable-background-timer-throttling",
    "--disable-renderer-backgrounding",
    "--disable-backgrounding-occluded-windows",
    "--window-size=1280,800",
];

/// Chromium is not installed here.
#[derive(Debug)]
pub struct NoBrowser;

fn installed() -> bool {
    static FOUND: OnceLock<bool> = OnceLock::new();
    *FOUND.get_or_init(|| {
        Command::new(PROGRAM)
            .arg("--version")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    })
}

/// True when Chromium can run. Else the caller's test is skipped, or fails
/// under `PODSTAGE_REQUIRE_BROWSER=1`.
pub fn present() -> bool {
    if installed() {
        return true;
    }
    if std::env::var_os("PODSTAGE_REQUIRE_BROWSER").is_some_and(|v| v == "1") {
        fail("PODSTAGE_REQUIRE_BROWSER=1 and no chromium on PATH");
    }
    // Written past the test harness's capture, which would hide it.
    let _ = writeln!(std::io::stderr(), "SKIPPED: no Chromium");
    false
}

/// A started browser, or None for a skipped test.
pub fn open() -> Option<Browser> {
    open_with(&[])
}

/// [`open`] with more flags.
pub fn open_with(flags: &[&str]) -> Option<Browser> {
    present().then(|| {
        must(
            Browser::launch_with(flags).map_err(|_| "no chromium"),
            "launch",
        )
    })
}

/// The document of `url` after `budget_ms` of virtual time.
pub fn dump_dom(url: &str, budget_ms: u32) -> String {
    let _one = lock(&CHROMIUM);
    let profile = must(tempfile::tempdir(), "profile");
    let mut command = Command::new(PROGRAM);
    command
        .args(FLAGS)
        .arg("--dump-dom")
        .arg(format!("--virtual-time-budget={budget_ms}"))
        .arg(format!("--user-data-dir={}", profile.path().display()))
        .arg(url);
    must(bounded(command, DUMP_WAIT), "chromium")
}

/// The stdout of `command`, or why it gave none: it is killed after `bound`,
/// so a hung program fails the test and does not hang the gate.
fn bounded(mut command: Command, bound: Duration) -> Result<String, String> {
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("does not start: {e}"))?;
    let (said, read) = last_lines(child.stderr.take());
    let (send, got) = mpsc::channel();
    let output = child.stdout.take();
    thread::spawn(move || {
        let mut text = Vec::new();
        if let Some(mut output) = output {
            let _ = output.read_to_end(&mut text);
        }
        let _ = send.send(text);
    });
    let Ok(text) = got.recv_timeout(bound) else {
        let _ = child.kill();
        let _ = child.wait();
        return Err(format!("no answer in {bound:?}; stderr: {}", tail(&said)));
    };
    let status = child.wait().map_err(|e| e.to_string())?;
    if !status.success() {
        // The program can end before its last lines are read.
        let _ = read.recv_timeout(Duration::from_secs(5));
        return Err(format!("{status}; stderr: {}", tail(&said)));
    }
    Ok(String::from_utf8_lossy(&text).into_owned())
}

/// The last lines of `stream`, collected while the program runs: an unread
/// pipe would stop it. The receiver ends when all of it is read.
fn last_lines(stream: Option<ChildStderr>) -> (Arc<Mutex<VecDeque<String>>>, mpsc::Receiver<()>) {
    let (open, read) = mpsc::channel();
    let lines = Arc::new(Mutex::new(VecDeque::new()));
    let kept = lines.clone();
    if let Some(stream) = stream {
        thread::spawn(move || {
            let _open = open;
            for line in BufReader::new(stream).lines().map_while(Result::ok) {
                let mut kept = lock(&kept);
                kept.push_back(line);
                if kept.len() > STDERR_LINES {
                    kept.pop_front();
                }
            }
        });
    }
    (lines, read)
}

fn tail(lines: &Mutex<VecDeque<String>>) -> String {
    lock(lines).iter().cloned().collect::<Vec<_>>().join(" | ")
}

struct Pipe {
    input: ChildStdin,
    messages: Receiver<Value>,
    last: u64,
}

/// One running Chromium. Each [`Browser::page`] has cookies and storage of
/// its own, so two pages are two devices.
pub struct Browser {
    child: Child,
    pipe: RefCell<Pipe>,
    /// Script errors and failed loads as `(session, line)`.
    errors: RefCell<Vec<(String, String)>>,
    _profile: TempDir,
    /// The last lines of Chromium's stderr, for a failure without an answer.
    said: Arc<Mutex<VecDeque<String>>>,
    _one: MutexGuard<'static, ()>,
}

impl Browser {
    pub fn launch() -> Result<Browser, NoBrowser> {
        Browser::launch_with(&[])
    }

    fn launch_with(flags: &[&str]) -> Result<Browser, NoBrowser> {
        if !installed() {
            return Err(NoBrowser);
        }
        let one = lock(&CHROMIUM);
        let profile = must(tempfile::tempdir(), "profile");
        let mut child = must(
            Command::new("sh")
                .arg("-c")
                // Order matters: fd 3 and 4 take the pipes before stdin and
                // stdout are pointed away from them.
                .arg("exec \"$@\" 3<&0 4>&1 </dev/null >/dev/null")
                .arg("sh")
                .arg(PROGRAM)
                .args(FLAGS)
                .args(flags)
                .arg("--remote-debugging-pipe")
                .arg(format!("--user-data-dir={}", profile.path().display()))
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn(),
            "start chromium",
        );
        let (said, _) = last_lines(child.stderr.take());
        let (Some(input), Some(output)) = (child.stdin.take(), child.stdout.take()) else {
            fail("chromium has no pipes");
        };
        let (send, messages) = mpsc::channel();
        thread::spawn(move || {
            let mut reader = BufReader::new(output);
            let mut frame = Vec::new();
            while reader.read_until(0, &mut frame).is_ok_and(|n| n > 0) {
                if frame.last() == Some(&0) {
                    frame.pop();
                }
                let Ok(value) = serde_json::from_slice(&frame) else {
                    break;
                };
                if send.send(value).is_err() {
                    break;
                }
                frame.clear();
            }
        });
        Ok(Browser {
            child,
            pipe: RefCell::new(Pipe {
                input,
                messages,
                last: 0,
            }),
            errors: RefCell::new(Vec::new()),
            _profile: profile,
            said,
            _one: one,
        })
    }

    /// A blank page in a browser context of its own.
    pub fn page(&self) -> Page<'_> {
        let context = self.call(None, "Target.createBrowserContext", json!({}));
        let target = self.call(
            None,
            "Target.createTarget",
            json!({"url": "about:blank", "newWindow": true,
                "browserContextId": context["browserContextId"]}),
        );
        self.attach(&target["targetId"])
    }

    /// The page of the target `target`, ready to be driven.
    fn attach(&self, target: &Value) -> Page<'_> {
        let attached = self.call(
            None,
            "Target.attachToTarget",
            json!({"targetId": target, "flatten": true}),
        );
        let (Some(session), Some(target)) = (attached["sessionId"].as_str(), target.as_str())
        else {
            fail(format!("no session: {attached}"));
        };
        let page = Page {
            browser: self,
            session: session.to_owned(),
            target: target.to_owned(),
        };
        for domain in ["Page.enable", "Runtime.enable", "Log.enable"] {
            page.call(domain, json!({}));
        }
        page.call(
            "Emulation.setDeviceMetricsOverride",
            json!({"width": 1280, "height": 800, "deviceScaleFactor": 1, "mobile": false}),
        );
        page.call(
            "Emulation.setFocusEmulationEnabled",
            json!({"enabled": true}),
        );
        page
    }

    /// The target the page `opener` opened, None while there is none.
    fn opened_by(&self, opener: &str) -> Option<Value> {
        let targets = self.call(None, "Target.getTargets", json!({}));
        let all = targets["targetInfos"].as_array()?;
        all.iter()
            .find(|t| t["openerId"] == opener && t["type"] == "page")
            .map(|t| t["targetId"].clone())
    }

    /// The result of `method`, or the failure of the test.
    fn call(&self, session: Option<&str>, method: &str, params: Value) -> Value {
        match self.try_call(session, method, params) {
            Ok(result) => result,
            Err(e) => fail(format!("{method}: {e}")),
        }
    }

    /// Err is the protocol's own error, which a navigation under an
    /// evaluation raises.
    fn try_call(
        &self,
        session: Option<&str>,
        method: &str,
        params: Value,
    ) -> Result<Value, String> {
        let mut pipe = self.pipe.borrow_mut();
        pipe.last += 1;
        let id = pipe.last;
        let mut message = json!({"id": id, "method": method, "params": params});
        if let Some(session) = session {
            message["sessionId"] = json!(session);
        }
        let mut frame = message.to_string().into_bytes();
        frame.push(0);
        must(pipe.input.write_all(&frame), "write to chromium");
        let until = Instant::now() + WAIT;
        loop {
            let left = until.saturating_duration_since(Instant::now());
            let Ok(mut got) = pipe.messages.recv_timeout(left) else {
                fail(format!(
                    "chromium gave no answer to {method}; stderr: {}",
                    tail(&self.said)
                ));
            };
            if got["id"].as_u64() == Some(id) {
                if let Some(error) = got.get("error") {
                    return Err(error.to_string());
                }
                return Ok(got["result"].take());
            }
            // A page that closes takes the answers it owes with it.
            if session.is_some()
                && got["method"] == "Target.detachedFromTarget"
                && got["params"]["sessionId"].as_str() == session
            {
                return Err(CLOSED.to_owned());
            }
            self.event(&got);
        }
    }

    fn event(&self, message: &Value) {
        let params = &message["params"];
        let line = match message["method"].as_str() {
            Some("Runtime.exceptionThrown") => {
                let details = &params["exceptionDetails"];
                Some(format!(
                    "exception: {}",
                    details["exception"]["description"]
                        .as_str()
                        .or_else(|| details["text"].as_str())
                        .unwrap_or_default()
                ))
            }
            Some("Runtime.consoleAPICalled")
                if matches!(params["type"].as_str(), Some("error" | "assert")) =>
            {
                Some(format!("console: {}", params["args"]))
            }
            Some("Log.entryAdded") if params["entry"]["level"] == "error" => Some(format!(
                "log: {} {}",
                params["entry"]["text"].as_str().unwrap_or_default(),
                params["entry"]["url"].as_str().unwrap_or_default()
            )),
            _ => None,
        };
        if let Some(line) = line {
            let session = message["sessionId"].as_str().unwrap_or_default().to_owned();
            self.errors.borrow_mut().push((session, line));
        }
    }
}

impl Drop for Browser {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_a_program_that_hangs_or_fails_is_named() {
        let mut hangs = Command::new("sleep");
        hangs.arg("30");
        let said = bounded(hangs, Duration::from_millis(100)).unwrap_err();
        assert!(said.contains("no answer"), "{said}");

        let mut dies = Command::new("sh");
        dies.args(["-c", "echo broken >&2; exit 3"]);
        let said = bounded(dies, Duration::from_secs(10)).unwrap_err();
        assert!(said.contains("broken") && said.contains('3'), "{said}");
    }
}
