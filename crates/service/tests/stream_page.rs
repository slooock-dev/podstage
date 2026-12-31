//! The stream page of the Android app and of a desktop browser
//! (`clients/android/.../assets/play`), loaded in headless Chromium with a
//! fake app object, or a fake web UI behind the tab (`tab`), and a fake
//! WebTransport: what it opens with the ticket, what it says when the stream
//! ends, and that the token stays out of the document.

use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::Arc;
use std::thread;

use podstage_core::session::files::ANDROID_ORIGIN;
use podstage_testkit::browser::{dump_dom, present};
use podstage_testkit::covers;
use serde_json::json;

mod desk;
mod mode;
mod tab;

const TOKEN: &str = "5ec5ec5ec5ec5ec5ec5ec5ec5ec5ec5ec5ec5ec5ec5ec5ec";

fn assets() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../clients/android/app/src/main/assets/play")
}

fn handle(stream: TcpStream, script: &str) {
    let mut reader = BufReader::new(match stream.try_clone() {
        Ok(s) => s,
        Err(_) => return,
    });
    let mut line = String::new();
    if reader.read_line(&mut line).unwrap_or(0) == 0 {
        return;
    }
    let target = line
        .split_whitespace()
        .nth(1)
        .unwrap_or_default()
        .to_owned();
    let mut header = String::new();
    while reader.read_line(&mut header).unwrap_or(0) != 0 && header != "\r\n" {
        header.clear();
    }
    let name = target.trim_start_matches('/');
    let body = if name == "__test.js" {
        Some(script.as_bytes().to_vec())
    } else {
        std::fs::read(assets().join(name)).ok()
    };
    let mime = match name.rsplit_once('.').map(|(_, e)| e) {
        Some("html") => "text/html; charset=utf-8",
        Some("css") => "text/css",
        Some("js") => "text/javascript",
        Some("json") => "application/json",
        _ => "text/plain",
    };
    let status = if body.is_some() { 200 } else { 404 };
    let mut body = body.unwrap_or_default();
    if name == "index.html" {
        body = String::from_utf8_lossy(&body)
            .replacen("<link", "<script src=\"__test.js\"></script><link", 1)
            .into_bytes();
    }
    let mut out = stream;
    let head = format!(
        "HTTP/1.1 {status} X\r\nContent-Type: {mime}\r\nContent-Length: {}\r\n\
         Connection: close\r\n\r\n",
        body.len()
    );
    let _ = out.write_all(head.as_bytes());
    let _ = out.write_all(&body);
}

/// The page's document after `ticket` is handed over. `server` is what the
/// fake stream does: `refuse` (the connection fails), or control messages
/// `[type, text, ..]`: the first answers the page's start, the second the
/// empty start that asks for the media.
/// The fake records what the page opened and sent on `<html>`, and the spy
/// which console and storage calls ran (`data-calls`) and which of them
/// carried the token (`data-leaked`).
fn page(lang: &str, ticket: &str, server: &str) -> String {
    page_after("", lang, ticket, server)
}

/// [`page`] with `preset` run first.
fn page_after(preset: &str, lang: &str, ticket: &str, server: &str) -> String {
    let script = format!(
        r#"
{preset}
const root = document.documentElement;
const note = (e) => {{ root.dataset.errors = (root.dataset.errors || "") + String(e) + "; "; }};
const said = (v) => v instanceof Error ? v.message + v.stack : typeof v === "string" ? v : JSON.stringify(v);
const spy = (owner, method, name) => {{
  const real = owner[method];
  owner[method] = function (...args) {{
    root.dataset.calls = (root.dataset.calls || "") + name + " ";
    if (args.map(said).join(" ").includes("{TOKEN}")) root.dataset.leaked = (root.dataset.leaked || "") + name + " ";
    return real.apply(this, args);
  }};
}};
for (const level of ["log", "info", "warn", "error", "debug", "trace"]) spy(console, level, "console." + level);
spy(Storage.prototype, "setItem", "storage.setItem");
spy(IDBFactory.prototype, "open", "indexedDB.open");
spy(IDBObjectStore.prototype, "put", "indexedDB.put");
spy(IDBObjectStore.prototype, "add", "indexedDB.add");
console.log("probe");
window.addEventListener("error", (e) => note(e.message));
window.addEventListener("unhandledrejection", (e) => note(e.reason));
document.addEventListener("securitypolicyviolation", (e) => note("CSP " + e.violatedDirective));
Object.defineProperty(navigator, "language", {{ get: () => "{lang}" }});
window.podstagePlayer = {{ postMessage: (m) => {{
  const type = JSON.parse(m).type;
  root.dataset.said = (root.dataset.said || "") + type + " ";
  if (type === "ready") setTimeout(() => this.podstagePlayer.onmessage({{ data: {ticket} }}), 0);
}} }};
const server = {server};
// No audio device: loading the worklet never ends under virtual time.
window.AudioContext = class {{ constructor() {{ throw new Error("no audio"); }} }};
window.VideoDecoder = class {{ static async isConfigSupported(c) {{ return {{ supported: true }}; }} }};
window.WebTransport = class {{
  constructor(url, options) {{
    const hash = options.serverCertificateHashes[0];
    const expected = Array.from({{ length: 32 }}, (_, i) => (i * 7 + 3) % 256);
    root.dataset.opened = String(url.endsWith("/stream?token={TOKEN}") && hash.algorithm === "sha-256"
      && String(Array.from(hash.value)) === String(expected));
    this.ready = server === "refuse" ? Promise.reject(new Error("refused " + url)) : Promise.resolve();
    // A connection that fails rejects both promises.
    this.closed = server === "refuse" ? Promise.reject(new Error("closed " + url)) : new Promise(() => {{}});
    this.datagrams = {{ readable: new ReadableStream(), writable: new WritableStream() }};
    if (window.newBufferName) this.datagrams.incomingMaxBufferedDatagrams = 1;
    const datagrams = this.datagrams;
    this.buffers = () => `${{datagrams.incomingMaxBufferedDatagrams}} ${{datagrams.incomingHighWaterMark}}`;
    window.transport = this;
  }}
  async createBidirectionalStream() {{
    let answer;
    const send = (at) => {{
      if (at >= server.length) return;
      const text = new TextEncoder().encode(server[at + 1]);
      const out = new Uint8Array(5 + text.length);
      new DataView(out.buffer).setUint32(0, text.length + 1, true);
      out[4] = server[at];
      out.set(text, 5);
      answer.enqueue(out);
    }};
    const readable = new ReadableStream({{ start(c) {{ answer = c; }} }});
    const writable = new WritableStream({{ write(bytes) {{
      if (bytes[4] !== 1) return;
      if (bytes.length === 5) {{ root.dataset.media = "true"; send(2); return; }}
      root.dataset.start = new TextDecoder().decode(bytes.subarray(5));
      root.dataset.buffers = window.transport.buffers();
      send(0);
    }} }});
    return {{ readable, writable }};
  }}
  close() {{}}
}};
"#
    );
    let dom = dump(script);
    assert!(!dom.contains(TOKEN), "the token is in the document: {dom}");
    assert!(
        !dom.contains("data-leaked"),
        "the token was logged or stored: {dom}"
    );
    dom
}

/// The page's document with `script` run before the page's own.
fn dump(script: String) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let port = listener.local_addr().expect("addr").port();
    let script = Arc::new(script);
    thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let script = script.clone();
            thread::spawn(move || handle(stream, &script));
        }
    });
    let dom = dump_dom(&format!("http://127.0.0.1:{port}/index.html"), 4000);
    if let Some(at) = dom.find("data-errors=\"") {
        panic!("script errors: {}", &dom[at..(at + 400).min(dom.len())]);
    }
    dom
}

/// A `Player` of `stream.js` driven by `body`, with no app and no
/// connection. `body` has `Player`, `player`, `root`, `frame(n)` (a key
/// frame) and `tick()`; what the player ended with is on `data-ended`.
fn drive(lang: &str, body: &str) -> String {
    dump(format!(
        r#"
const root = document.documentElement;
const note = (e) => {{ root.dataset.errors = (root.dataset.errors || "") + String(e) + "; "; }};
window.addEventListener("error", (e) => note(e.message));
window.addEventListener("unhandledrejection", (e) => note(e.reason));
Object.defineProperty(navigator, "language", {{ get: () => "{lang}" }});
window.podstagePlayer = {{ postMessage: () => {{}} }};
Promise.all([import("./stream.js"), import("./i18n.js")]).then(async ([{{ Player }}, {{ loadCatalog }}]) => {{
  await loadCatalog();
  const ended = [];
  const player = new Player({{ ticket: {{}}, title: "stream-a", onClose: (message, failed) => {{
    ended.push(`${{failed}} ${{message}}`);
    root.dataset.ended = ended.join("|");
  }} }});
  player.buildUi();
  player.params = {{ codec: "h264", width: 1280, height: 800, fps: 60 }};
  const frame = (n) => ({{ number: n, key: true, timestamp: n,
    shards: {{ assemble: () => new Uint8Array([0, 0, 0, 1, 0x65, 0]), recovered: 0 }} }});
  const tick = () => new Promise((resolve) => setTimeout(resolve, 0));
  {body}
}}).catch(note);
"#
    ))
}

/// A decoder that fails each unit where `fails(acceleration, n)` says so and
/// gives a picture otherwise; `data-configs` lists the accelerations it was
/// configured with.
fn fake_decoder(fails: &str) -> String {
    format!(
        r#"
  const fails = {fails};
  const configs = [];
  let units = 0;
  window.VideoDecoder = class {{
    static async isConfigSupported(c) {{
      root.dataset.asked = `${{c.codec}} ${{c.hardwareAcceleration}}`;
      return {{ supported: window.noSoftware !== true }};
    }}
    constructor(init) {{ this.init = init; this.state = "unconfigured"; }}
    configure(config) {{
      this.acceleration = config.hardwareAcceleration;
      configs.push(this.acceleration);
      root.dataset.configs = configs.join(",");
      this.state = "configured";
    }}
    decode(chunk) {{
      const n = units++;
      queueMicrotask(() => {{
        if (this.state !== "configured") return;
        if (!fails(this.acceleration, n)) return this.init.output({{ timestamp: chunk.timestamp, close() {{}} }});
        this.state = "closed";
        this.init.error(new Error("broken"));
      }});
    }}
    close() {{ this.state = "closed"; }}
  }};
  player.renderer = {{ draw: (f) => f.close(), close() {{}}, play() {{}} }};
"#
    )
}

/// The value of the attribute `data-{name}` of `<html>`.
fn data<'a>(dom: &'a str, name: &str) -> &'a str {
    let mark = format!("data-{name}=\"");
    let Some(at) = dom.find(&mark) else {
        return "";
    };
    dom[at + mark.len()..].split('"').next().unwrap_or("")
}

#[test]
fn a_failing_hardware_decoder_gives_way_to_software() {
    if !present() {
        return;
    }
    covers!("F-BRS-09");
    let body = fake_decoder(r#"(acceleration) => acceleration !== "prefer-software""#)
        + "for (let n = 0; n < 40; n++) { player.decode(frame(n)); await tick(); }
           root.dataset.done = String(player.totals.frames);";
    let dom = drive("en", &body);
    let configs: Vec<&str> = data(&dom, "configs").split(',').collect();
    // 30 failures on the first choice, then one software decoder that stays.
    assert_eq!(configs.len(), 31, "{configs:?}");
    assert!(configs[..30].iter().all(|c| *c == "no-preference"));
    assert_eq!(configs[30], "prefer-software");
    assert_eq!(data(&dom, "done"), "10", "{dom}");
    assert_eq!(data(&dom, "ended"), "", "{dom}");
}

#[test]
fn a_decoder_that_also_fails_in_software_ends_the_stream_with_a_message() {
    if !present() {
        return;
    }
    covers!("F-BRS-09");
    let body = fake_decoder("() => true")
        + "for (let n = 0; n < 90; n++) { player.decode(frame(n)); await tick(); }";
    for (lang, message) in [
        ("en", "true The video decoder of this device failed."),
        (
            "de-DE",
            "true Der Videodecoder dieses Geräts ist ausgefallen.",
        ),
    ] {
        let dom = drive(lang, &body);
        let configs: Vec<&str> = data(&dom, "configs").split(',').collect();
        assert_eq!(configs.len(), 60, "{configs:?}");
        assert_eq!(configs[59], "prefer-software");
        assert!(data(&dom, "ended").starts_with(message), "{dom}");
        assert!(!data(&dom, "ended").contains('|'), "{dom}");
    }
}

#[test]
fn failures_between_pictures_keep_the_decoder() {
    if !present() {
        return;
    }
    covers!("F-BRS-09");
    // Losses on the network, not the decoder: every other unit fails.
    let body = fake_decoder("(acceleration, n) => n % 2 === 0")
        + "for (let n = 0; n < 100; n++) { player.decode(frame(n)); await tick(); }";
    let dom = drive("en", &body);
    assert!(!data(&dom, "configs").contains("software"), "{dom}");
    assert_eq!(data(&dom, "ended"), "", "{dom}");
}

#[test]
fn a_codec_without_a_software_decoder_is_left_out_from_then_on() {
    if !present() {
        return;
    }
    covers!("F-BRS-09");
    let body = fake_decoder("() => true")
        + "window.noSoftware = true;
           player.params = { codec: \"hevc\", width: 1280, height: 800, fps: 60 };
           for (let n = 0; n < 40; n++) { player.decode(frame(n)); await tick(); }
           root.dataset.kept = localStorage.getItem(\"stream-unusable-codecs\");";
    let dom = drive("en", &body);
    let configs: Vec<&str> = data(&dom, "configs").split(',').collect();
    assert_eq!(configs.len(), 30, "no software decoder is tried: {dom}");
    assert!(data(&dom, "asked").ends_with("prefer-software"), "{dom}");
    assert_eq!(data(&dom, "kept"), "hevc", "{dom}");
    assert!(
        data(&dom, "ended").starts_with("true This device cannot decode the codec"),
        "{dom}"
    );
}

#[test]
fn an_unusable_codec_is_not_offered_again() {
    if !present() {
        return;
    }
    covers!("F-BRS-09", "F-BRS-08");
    let offered = |kept: &str| {
        let preset = format!("localStorage.setItem(\"stream-unusable-codecs\", \"{kept}\");");
        page_after(&preset, "en", &ticket(), r#"[5, "stop"]"#)
    };
    let dom = offered("hevc");
    assert!(
        dom.contains("&quot;codecs&quot;:[&quot;h264&quot;,&quot;av1&quot;]"),
        "{dom}"
    );
    // A list that would leave nothing is not followed.
    let dom = offered("hevc,h264,av1");
    assert!(
        dom.contains("&quot;codecs&quot;:[&quot;hevc&quot;"),
        "{dom}"
    );
}

#[test]
fn a_ready_that_does_not_parse_ends_the_stream_with_a_message() {
    if !present() {
        return;
    }
    covers!("F-BRS-08");
    let dom = page("en", &ticket(), r#"[1, "{nonsense"]"#);
    assert!(
        dom.contains(">The stream could not be started.</p>"),
        "{dom}"
    );
}

#[test]
fn a_picture_that_came_during_the_audio_setup_leaves_no_waiting_notice() {
    if !present() {
        return;
    }
    covers!("F-BRS-08");
    let ready = |during: &str| {
        let body = format!(
            r#"
  // A plain canvas: a <video> fed by generated tracks can stall virtual time.
  player.useVideo = false;
  player.view = document.createElement("canvas");
  player.view.getContext = () => ({{ drawImage() {{}} }});
  player.setupAudio = async () => {{ {during} }};
  await player.onReady(player.params);
  root.dataset.notice = player.status.hidden ? "" : player.status.textContent;
  root.dataset.done = "true";
"#
        );
        drive("en", &body)
    };
    let dom = ready("player.render({ timestamp: 0, close() {} });");
    assert_eq!(data(&dom, "done"), "true", "{dom}");
    assert_eq!(data(&dom, "notice"), "", "{dom}");
    // Without a picture the notice stands.
    let dom = ready("");
    assert_eq!(
        data(&dom, "notice"),
        "Waiting for the first frame…",
        "{dom}"
    );
}

/// 32 different bytes, so a wrong offset or order in the page shows.
fn cert_hash() -> String {
    (0..32u32)
        .map(|i| format!("{:02x}", (i * 7 + 3) % 256))
        .collect()
}

/// A ticket of `url` and `hash` as the app hands it over: a JSON string, as a
/// JS string.
fn handed(url: &str, hash: &str) -> String {
    let ticket = json!({"sandbox": "stream-a", "url": url, "cert_hash": hash, "token": TOKEN});
    serde_json::to_string(&ticket.to_string()).expect("json")
}

fn url() -> String {
    format!("https://192.168.1.50:48111/stream?token={TOKEN}")
}

fn ticket() -> String {
    handed(&url(), &cert_hash())
}

#[test]
fn the_page_opens_the_tickets_url_with_its_hash_and_sends_start() {
    if !present() {
        return;
    }
    covers!("F-BRS-08");
    let dom = page("en", &ticket(), r#"[5, "something new"]"#);
    assert!(dom.contains("data-opened=\"true\""), "{dom}");
    assert!(dom.contains("data-start="), "{dom}");
    assert!(
        dom.contains("&quot;codecs&quot;:[&quot;hevc&quot;"),
        "{dom}"
    );
    // An unknown text of the host shows as received.
    assert!(dom.contains(">something new</p>"), "{dom}");
    assert!(dom.contains("data-said=\"ready ended \""), "{dom}");
}

#[test]
fn the_hosts_texts_are_said_in_the_devices_language() {
    if !present() {
        return;
    }
    covers!("F-BRS-08");
    let dom = page(
        "de-DE",
        &ticket(),
        r#"[5, "This stream's ticket ran out. Start the stream again."]"#,
    );
    assert!(
        dom.contains("Das Ticket dieses Streams ist abgelaufen."),
        "{dom}"
    );
    assert!(dom.contains(">Zurück</button>"), "{dom}");

    let dom = page(
        "de-DE",
        &ticket(),
        r#"[5, "A frame rate of 300 is not supported."]"#,
    );
    assert!(
        dom.contains("Eine Bildrate von 300 wird nicht unterstützt."),
        "{dom}"
    );
}

#[test]
fn a_failed_connection_names_the_address_and_never_the_token() {
    if !present() {
        return;
    }
    covers!("F-BRS-08");
    let dom = page("en", &ticket(), r#""refuse""#);
    assert!(
        dom.contains("The stream connection to 192.168.1.50:48111 failed."),
        "{dom}"
    );
}

#[test]
fn a_hand_over_that_is_no_ticket_opens_nothing() {
    if !present() {
        return;
    }
    covers!("F-BRS-08");
    // Each is wrong in one way only.
    let plain = url().replace("https://", "http://");
    let elsewhere = url().replace("/stream?", "/other?");
    for bad in [
        handed(&plain, &cert_hash()),
        handed(&elsewhere, &cert_hash()),
        handed(&url(), &cert_hash()[2..]),
    ] {
        let dom = page("en", &bad, r#""refuse""#);
        assert!(
            dom.contains("podstage handed over no stream ticket."),
            "{dom}"
        );
        assert!(!dom.contains("data-opened"), "{dom}");
    }
}

#[test]
fn a_whole_stream_leaves_no_token_in_the_console_or_the_storage() {
    if !present() {
        return;
    }
    covers!("F-BRS-08");
    let ready = json!({"codec": "hevc", "width": 1280, "height": 800, "fps": 60,
        "audio_channels": 2, "audio_sample_rate": 48000, "audio_streams": 1,
        "audio_coupled_streams": 1, "audio_mapping": [0, 1]});
    let server = json!([1, ready.to_string(), 3, "The session ended."]);
    let dom = page("en", &ticket(), &server.to_string());
    assert!(dom.contains("data-media=\"true\""), "no media start: {dom}");
    assert!(dom.contains(">The session ended.</p>"), "{dom}");
    // The spies saw calls, so their silence about the token means something.
    assert!(dom.contains("console.log "), "{dom}");
    assert!(dom.contains("storage.setItem "), "{dom}");
}

/// A file of the Android app's main source set.
fn app_file(path: &str) -> String {
    let main = assets().join("../..").join(path);
    std::fs::read_to_string(main).expect("app file")
}

#[test]
fn the_app_serves_the_page_from_the_origin_the_host_admits() {
    covers!("F-AND-01", "F-BRS-08");
    // The stream refuses every other origin, so a change on one side alone
    // ends every "Play here".
    let play = app_file("java/io/github/slooock_dev/podstage/PlayActivity.kt");
    assert!(play.contains(&format!("ORIGIN = \"{ANDROID_ORIGIN}\"")));
    assert!(play.contains("$ORIGIN/assets/play/index.html"));
    // A failed connection names the URL with the token on the console.
    assert!(play.contains("onConsoleMessage(message: ConsoleMessage) = true"));
}

#[test]
fn the_stream_activity_is_the_apps_own() {
    covers!("F-AND-03");
    let manifest = app_file("AndroidManifest.xml");
    let at = manifest.find("\".PlayActivity\"").expect("PlayActivity");
    let activity = &manifest[at..at + manifest[at..].find("/>").expect("end")];
    // Exported, another app could hand it a ticket or start it.
    assert!(activity.contains("android:exported=\"false\""));
    assert!(manifest.contains("android:allowBackup=\"false\""));
}

#[test]
fn a_dead_renderer_does_not_take_the_app_along() {
    covers!("F-AND-01");
    // Both views may share one renderer process: a view without the
    // callback lets Android kill the app.
    for name in ["MainActivity.kt", "PlayActivity.kt"] {
        let source = app_file(&format!("java/io/github/slooock_dev/podstage/{name}"));
        assert!(
            source.contains("override fun onRenderProcessGone("),
            "{name}"
        );
    }
    let play = app_file("java/io/github/slooock_dev/podstage/PlayActivity.kt");
    assert!(play.contains("private var pending: String?"));
}
