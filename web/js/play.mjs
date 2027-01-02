// Play mode: sandbox tiles and a session screen per sandbox. Sofa density:
// text from 24 px, targets from 64 px at 1280x800, arrows/Enter/Escape and
// the gamepad through focus.mjs. What a sandbox shows is decided in
// play_state.mjs. The stream runs in Moonlight, or in the stream page ("Play
// here"): the Android app's own through its bridge, in a browser a tab of its
// own (play_tab.mjs). The screen says what to add in Moonlight, opens either,
// and starts Steam's sign-in over the stream.
//
// GET state is polled every POLL_MS while Play is shown and the page is
// visible. A poll rebuilds the screen only when what it shows changed
// (stats, run time and job lines are patched in place): a rebuild during a
// hold would reset the Stop fill, and one during typing would drop focus.
//
// Names from the host (sandbox, game, job log) reach the page as text nodes
// only (dom.el).

import { api } from "./api.mjs";
import { registerPlay } from "./app.mjs";
import { append, clear, el } from "./dom.mjs";
import { focus, focusables } from "./focus.mjs";
import { holdButton } from "./hold.mjs";
import { blockerText, t } from "./i18n.mjs";
import { playJobRefusal, playRefusal, refusal } from "./manage/util.mjs";
import { playActions } from "./play_actions.mjs";
import { closeOverlay, openNewSandbox, openOverlay, overlayOpen, setFallback } from "./play_overlay.mjs";
import {
  moonlightBridge, needsLogin, playerBlocked, playerBridge, sandboxState, sessionJob, sessionOf, surfaceRow,
} from "./play_state.mjs";
import { canPlay, streamPage } from "./play_tab.mjs";
import {
  connectView, legend, percent, playsOnly, resolutionLabel, runTime, stateLabel, stats, streamMode,
  surfaceLine, tilesModel, tilesView,
} from "./play_view.mjs";
import { drawPreview } from "./preview.mjs";
import { besideLine, desktopLines, noticeLines, previewText } from "./session_lines.mjs";

const POLL_MS = 2000;
const PREVIEW_MS = 5000;
// Host unreachable: seconds before each retry; the last repeats.
const RETRY_S = [2, 4, 8];
const HOLD_MS = 1000;

const ui = {
  gen: 0,
  root: null,
  ctx: null,
  state: null,
  view: { name: "tiles" },
  sig: "",
  where: "",
  // The last action's error, kept until the next action or view; the last
  // poll's error, kept until a poll succeeds.
  note: "",
  pollNote: "",
  focusKey: null,
  // Sandboxes whose stop this page sent and has not seen end.
  stopping: new Set(),
  // Sandboxes whose sign-in or its finish this page sent and has not seen end.
  signing: new Set(),
  // Sandboxes whose "Play here" is under way; those whose tab has not
  // answered yet.
  playing: new Set(),
  tabs: new Set(),
  // {sandbox, info}: the Moonlight connect info of the screen shown.
  connect: null,
  disposers: [],
  timer: null,
  live: null,
  preview: { sandbox: "", etag: "", canvas: null, message: null, box: null, timer: null },
  unreachable: null,
};

// -- helpers -------------------------------------------------------------------

function sandboxNamed(name) {
  return ((ui.state && ui.state.sandboxes) || []).find((s) => s.name === name) || null;
}

function notes() {
  return [ui.note, ui.pollNote].filter(Boolean).map((text) =>
    el("p", { class: "error note", role: "alert" }, text));
}

// -- host unreachable ----------------------------------------------------------

function showUnreachable() {
  if (ui.unreachable) return;
  clearTimeout(ui.timer);
  const status = el("p", { class: "muted", role: "status" });
  const u = { attempt: 0, left: 0, timer: null, status, layer: null };
  ui.unreachable = u;
  u.layer = openOverlay([
    el("h2", {}, t("Host unreachable")),
    status,
    el("div", { class: "actions" },
      el("button", { type: "button", class: "primary", "data-focus": true, onclick: () => retryNow() },
        t("Try now"))),
  ], "unreachable");
  countdown();
}

function countdown() {
  const u = ui.unreachable;
  if (!u) return;
  clearInterval(u.timer);
  u.left = RETRY_S[Math.min(u.attempt, RETRY_S.length - 1)];
  const show = () => {
    u.status.textContent = t("{host}, next try in {s} s",
      { host: (ui.ctx && ui.ctx.hello && ui.ctx.hello.host) || "", s: u.left });
  };
  show();
  u.timer = setInterval(() => {
    u.left -= 1;
    if (u.left <= 0) retryNow();
    else show();
  }, 1000);
}

async function retryNow() {
  const u = ui.unreachable;
  if (!u || u.busy) return;
  clearInterval(u.timer);
  u.busy = true;
  u.status.textContent = t("Trying …");
  let state = null;
  try {
    state = await api.get("state");
  } catch (err) {
    u.busy = false;
    if (err.status === 0) {
      u.attempt += 1;
      countdown();
      return;
    }
  }
  ui.unreachable = null;
  closeOverlay(u.layer);
  if (state) ui.state = state;
  render();
  schedule(ui.gen);
}

// -- polling -------------------------------------------------------------------

function shown(gen) {
  return gen === ui.gen && ui.root && ui.root.isConnected && !ui.root.hidden;
}

function schedule(gen) {
  clearTimeout(ui.timer);
  if (!shown(gen) || ui.unreachable || document.visibilityState !== "visible") return;
  ui.timer = setTimeout(() => poll(gen), POLL_MS);
}

async function poll(gen) {
  if (!shown(gen) || document.visibilityState !== "visible") return;
  await refresh();
  schedule(gen);
}

// Network errors open the overlay; 503 (state locked, too many
// connections) waits for the next poll.
function apiFailed(err) {
  if (err && err.status === 0) {
    showUnreachable();
    return true;
  }
  return false;
}

async function refresh() {
  try {
    ui.state = await api.get("state");
  } catch (err) {
    if (!apiFailed(err)) ui.pollNote = err.status === 503 ? "" : refusal(err);
    render();
    return;
  }
  ui.pollNote = "";
  render();
}

// -- actions -------------------------------------------------------------------

async function stop(name) {
  // A second full hold while the first stop is out is ignored.
  if (ui.stopping.has(name)) return;
  const session = sessionOf(ui.state, name);
  ui.stopping.add(name);
  ui.note = "";
  let res;
  try {
    // since names the start this page saw: a later one keeps running.
    const body = { sandbox: name };
    if (session && session.since) body.since = session.since;
    res = await api.post("session/stop", body);
  } catch (err) {
    ui.stopping.delete(name);
    if (apiFailed(err)) return;
    ui.note = playRefusal(err);
    render();
    return;
  }
  render();
  try {
    const final = await api.job(res.job);
    if (final.state !== "done") ui.note = playJobRefusal(final) || t("The session did not stop.");
  } catch (err) {
    apiFailed(err);
  } finally {
    ui.stopping.delete(name);
  }
  await refresh();
}

async function setSurface(name, value, key) {
  ui.note = "";
  ui.focusKey = key;
  try {
    await api.patch(`sandboxes/${encodeURIComponent(name)}`, { surface: value });
  } catch (err) {
    if (apiFailed(err)) return;
    ui.note = err.code === "session_running"
      ? t("Stop the session to switch the surface.")
      : (err.fields && err.fields.surface) || refusal(err);
  }
  await refresh();
}

const { signIn, finishSignIn, playHere } = playActions({ ui, render, refresh, apiFailed });

// -- navigation ----------------------------------------------------------------

async function loadConnect(name) {
  let info = null;
  try {
    info = await api.post("session/connect", { sandbox: name });
  } catch (err) {
    if (apiFailed(err)) return;
  }
  if (ui.view.name !== "session" || ui.view.sandbox !== name) return;
  ui.connect = info && { sandbox: name, info };
  render();
}

function showTiles(from) {
  if (from) ui.focusKey = `tile:${from}`;
  ui.view = { name: "tiles" };
  ui.note = "";
  render();
}

function openSession(name) {
  if (!name) return;
  ui.view = { name: "session", sandbox: name };
  ui.note = "";
  ui.focusKey = null;
  ui.connect = null;
  render();
  loadConnect(name);
}

function newSandbox() {
  openNewSandbox((name) => {
    ui.focusKey = `tile:${name}`;
    refresh();
  }, apiFailed);
}

// -- session screen ------------------------------------------------------------

function sessionModel(name) {
  const sb = sandboxNamed(name);
  if (!sb || !sb.allowed) return null;
  const session = sessionOf(ui.state, name);
  const job = sessionJob(ui.state, name);
  const state = sandboxState(ui.state, sb);
  const hostDown = !ui.state.host.up;
  const connect = ui.connect && ui.connect.sandbox === name ? ui.connect.info : null;
  const idle = !session && !job;
  const tab = !hostDown && Boolean(streamPage(window, ui.ctx && ui.ctx.hello));
  return {
    name,
    state,
    hostDown,
    connect,
    moonlight: Boolean(moonlightBridge(window)) && Boolean(connect) && !hostDown && state !== "blocked",
    login: idle && sb.steam && needsLogin(sb),
    // Over a running session, or one this press can start.
    here: ((Boolean(playerBridge(window)) && !hostDown) || (tab && canPlay(window))) && (session
      ? session.status === "running"
      : idle && state === "ready" && !(sb.steam && needsLogin(sb))),
    playing: ui.playing.has(name),
    opening: ui.tabs.has(name),
    cannot: tab && !canPlay(window),
    outdated: playerBlocked(window) && !hostDown,
    finish: Boolean(session && session.login),
    busy: Boolean(job),
    signing: ui.signing.has(name),
    resolution: streamMode(session) || resolutionLabel(sb),
    surface: surfaceRow(sb, session),
    plays: playsOnly(ui.state),
    stopping: ui.stopping.has(name),
    job: job && job.progress ? job.progress.text : "",
    // A running session is not held up by the gates of a new start.
    blockers: session ? [] : sb.blockers.map(blockerText),
    // A reserved start has no preview to speak of yet.
    preview: session && session.status === "running" ? previewText(session) : "",
    warning: session ? desktopLines(session).join(" ") : "",
    notices: noticeLines(session),
    beside: besideLine(session),
    running: Boolean(session),
  };
}

function previewBox(name) {
  const p = ui.preview;
  if (p.sandbox !== name || !p.canvas) {
    p.sandbox = name;
    p.etag = "";
    p.canvas = el("canvas", { class: "preview-img", width: "1280", height: "800" });
    p.message = el("p", { class: "preview-msg muted", hidden: true });
    p.canvas.hidden = true;
  }
  // No empty box: shown with a frame or a message.
  p.box = el("div", { class: "preview", hidden: p.canvas.hidden && p.message.hidden }, p.canvas, p.message);
  return p.box;
}

function body(model) {
  const out = [el("p", { class: "mono muted" }, model.resolution)];
  const line = surfaceLine(model, (value, key) => setSurface(model.name, value, key));
  if (line) out.push(line);
  if (model.hostDown) out.push(el("p", { class: "warn" }, t("The stream host is not running.")));
  if (model.outdated) {
    out.push(el("p", { class: "warn" }, t("This WebView cannot open the stream. Update Android System WebView.")));
  }
  if (model.cannot) {
    out.push(el("p", { class: "muted" }, t("This browser cannot play the stream. Chrome, Edge and Firefox from version 155 can.")));
  }
  if (model.opening) {
    out.push(el("p", { role: "status" }, t("Go on past the browser's warning in the new tab. The stream starts there.")));
  }
  if (model.connect) out.push(connectView(model.connect));
  out.push(model.notices.map((text) => el("p", { class: "warn" }, text)));
  if (model.beside) out.push(el("p", { class: "muted" }, model.beside));
  if (model.blockers.length) {
    out.push(el("ul", { class: "reasons" }, model.blockers.map((text) => el("li", {}, text))));
  }
  if (model.job) out.push(el("p", { class: "mono muted job-line" }, model.job));
  if (model.running) {
    const box = previewBox(model.name);
    const text = model.preview;
    if (text) {
      // The next frame is drawn anew: a 304 would leave the text over it.
      ui.preview.etag = "";
      ui.preview.canvas.hidden = true;
      ui.preview.message.textContent = text;
      ui.preview.message.hidden = false;
      box.hidden = false;
    }
    ui.live.stats = stats();
    out.push(el("div", { class: "live" }, box, ui.live.stats.node));
    if (model.warning) out.push(el("p", { class: "warn" }, model.warning));
  }
  return out;
}

function sessionView(model) {
  const { name } = model;
  ui.live = { since: null, stats: null };
  const [label, tone] = stateLabel(model.state, sandboxNamed(name));
  const since = el("span", { class: "run-time mono" });
  if (model.running) ui.live.since = since;
  const head = el("div", { class: "session-head" },
    el("button", { type: "button", class: "back", "data-focus": true, "data-back": true,
      "data-key": "back", onclick: () => showTiles(name) }, `‹ ${name}`),
    el("span", { class: `state-label ${tone}` }, label),
    since);

  const main = mainActions(model);
  const parts = [head, el("div", { class: "session-body" }, body(model)),
    main.length ? el("div", { class: "actions" }, main) : null];
  const items = [["A", t("Select")], ["B", t("Back")]];
  if (model.running) {
    const stopBtn = el("button", { type: "button", class: "stop danger", "data-focus": true,
      "data-key": "stop", "data-action": "session.stop", disabled: model.stopping },
    el("span", { class: "fill", "aria-hidden": "true" }),
    el("span", { class: "label" }, model.stopping ? t("Stopping …") : t("Hold to stop {name}", { name })));
    ui.disposers.push(holdButton(stopBtn, HOLD_MS, () => stop(name)));
    parts.push(el("div", { class: "stop-row" }, stopBtn));
    items.push(["Y", t("hold: Stop session")]);
  }
  parts.push(notes());
  parts.push(legend(items));
  return parts;
}

// The screen's main buttons, the first one primary: finish a sign-in, start
// one, play the stream here, open it in Moonlight.
function mainActions(model) {
  const out = [];
  const add = (label, attrs, onclick) => {
    out.push(el("button", { type: "button", class: out.length ? "main" : "primary main", "data-focus": true,
      "data-key": attrs["data-action"], "data-main": out.length ? null : "",
      disabled: model.signing || model.busy || model.playing,
      onclick, ...attrs }, label));
  };
  if (model.finish) {
    add(t("Finish sign-in"), { "data-action": "session.finish_login" }, () => finishSignIn(model.name));
  }
  if (model.login) {
    add(t("Sign in over the stream"), { "data-action": "session.login" }, () => signIn(model.name));
  }
  if (model.here) {
    add(t("Play here"), { "data-action": "session.play_here" }, () => playHere(model.name));
  }
  if (model.moonlight) {
    add(t("Open in Moonlight"), { "data-action": "session.open_moonlight" }, () => moonlightBridge(window)
      .postMessage(JSON.stringify({ name: model.connect.name, app: model.connect.app })));
  }
  return out;
}

function patchLive() {
  const live = ui.live;
  if (!live || ui.view.name !== "session") return;
  const session = sessionOf(ui.state, ui.view.sandbox);
  if (!session) return;
  if (live.since) live.since.textContent = runTime(session.since);
  if (live.stats) {
    const load = ui.state.host.load || {};
    live.stats.game.textContent = session.game ? session.game.name : t("No game running");
    const fps = session.perf && session.perf.fps;
    live.stats.fps.textContent = fps === null || fps === undefined ? "- FPS" : `${Math.round(fps)} FPS`;
    live.stats.load.textContent =
      `GPU ${percent(load.gpu && load.gpu.percent)}   CPU ${percent(load.cpu_percent)}`;
  }
}

// -- preview -------------------------------------------------------------------

function previewWanted() {
  const p = ui.preview;
  const session = ui.view.name === "session" ? sessionOf(ui.state, ui.view.sandbox) : null;
  return Boolean(p.canvas && p.canvas.isConnected) && document.visibilityState === "visible"
    && Boolean(session) && session.preview === "ready" && p.sandbox === ui.view.sandbox
    && shown(ui.gen);
}

function schedulePreview() {
  const p = ui.preview;
  if (p.timer !== null || !previewWanted()) return;
  p.timer = setTimeout(async () => {
    p.timer = null;
    await loadPreview();
    schedulePreview();
  }, PREVIEW_MS);
}

async function loadPreview() {
  const p = ui.preview;
  if (!previewWanted()) return;
  const name = p.sandbox;
  // The screen may change while the request is out.
  const canvas = p.canvas;
  const got = await drawPreview(p, name, canvas, () => name === p.sandbox && canvas === p.canvas);
  if (got === "none") {
    canvas.hidden = true;
    p.message.hidden = true;
    if (p.box) p.box.hidden = true;
  } else if (got === "drawn") {
    canvas.hidden = false;
    p.message.hidden = true;
    if (p.box) p.box.hidden = false;
  }
}

// -- render --------------------------------------------------------------------

function defaultFocus() {
  const root = ui.root;
  if (!root) return;
  const items = focusables(root);
  // Never the surface switch: a second press would store the other surface.
  const pick = items.find((n) => n.dataset.main !== undefined)
    || items.find((n) => n.closest(".session-body") && !n.classList.contains("surface-step"))
    || items.find((n) => n.dataset.key === "back")
    // Never the Stop button: the first other control.
    || items.find((n) => !n.classList.contains("stop"));
  focus(pick || null);
}

function findKey(key) {
  if (!key) return null;
  return focusables(ui.root).find((n) => n.dataset.key === key) || null;
}

function render() {
  const root = ui.root;
  if (!root) return;
  if (!ui.state) {
    // No state yet: only the poll's error, until a poll succeeds.
    ui.sig = "";
    append(clear(root), notes());
    return;
  }
  let model;
  if (ui.view.name === "session") {
    model = sessionModel(ui.view.sandbox);
    if (!model) ui.view = { name: "tiles" };
  }
  if (ui.view.name === "tiles") model = tilesModel(ui.state);
  const sig = JSON.stringify([ui.view, ui.note, ui.pollNote, model]);
  if (sig === ui.sig && root.firstChild) {
    patchLive();
    schedulePreview();
    return;
  }
  ui.sig = sig;

  // Focus stays on its control while the screen keeps its state; a new
  // state starts on its first control.
  const where = ui.view.name === "session" ? `${ui.view.sandbox}:${model.state}` : "tiles";
  // The first screen after mount takes focus even from the bar's switch,
  // which the shell focuses while Play has no control yet.
  const first = ui.where === "";
  const active = document.activeElement;
  const pageHadFocus = !overlayOpen()
    && (first || !active || active === document.body || root.contains(active));
  const kept = where === ui.where && root.contains(active) ? active.dataset.key : null;
  const key = ui.focusKey || kept;
  ui.focusKey = null;
  ui.where = where;

  for (const dispose of ui.disposers) dispose();
  ui.disposers = [];
  ui.live = null;
  append(clear(root), ui.view.name === "session" ? sessionView(model) : tilesView(model, { open: openSession, add: newSandbox, notes: notes() }));
  root.dataset.view = ui.view.name;
  patchLive();

  if (pageHadFocus) {
    const target = findKey(key);
    if (target) focus(target);
    else defaultFocus();
  }
  if (ui.view.name === "session" && model.running) {
    loadPreview();
    schedulePreview();
  } else {
    // The next session starts without the last one's frame.
    ui.preview.canvas = null;
  }
}

// -- mount ---------------------------------------------------------------------

async function mount(root, ctx) {
  ui.gen += 1;
  const gen = ui.gen;
  ui.root = root;
  ui.ctx = ctx;
  ui.sig = "";
  ui.where = "";
  clearTimeout(ui.timer);
  root.classList.add("play");
  // Any answer but a network error waits for the next poll, as refresh()
  // does: a 503 here would otherwise leave Play without a poll.
  await refresh();
  schedule(gen);
}

document.addEventListener("visibilitychange", () => {
  clearTimeout(ui.timer);
  if (document.visibilityState === "visible" && shown(ui.gen) && !ui.unreachable) poll(ui.gen);
});

setFallback(() => {
  if (ui.root) defaultFocus();
});

registerPlay(mount);
