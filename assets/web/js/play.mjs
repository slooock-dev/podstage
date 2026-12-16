// Play mode: sandbox tiles, the session screen with one main action per
// state (play_state.mjs), the PIN pad and the overlays. Sofa density:
// text from 24 px, targets from 64 px at 1280x800, arrows/Enter/Escape and
// the gamepad through focus.mjs.
//
// GET state is polled every POLL_MS while Play is shown and the page is
// visible. A poll rebuilds the screen only when what it shows changed
// (stats, run time and job lines are patched in place): a rebuild during a
// hold would reset the Stop fill, and one during typing would drop focus.
//
// Names from the host (sandbox, game, device, job log) reach the page as
// text nodes only (dom.el).

import { api } from "./api.mjs";
import { registerPlay } from "./app.mjs";
import { append, clear, el } from "./dom.mjs";
import { deliberate, focus, focusFirst, focusables } from "./focus.mjs";
import { holdButton } from "./hold.mjs";
import { blockerText, t } from "./i18n.mjs";
import {
  ANSWER_FOR, RESOLUTION_PRESETS, actionRow, gateAnswer, moonlightBridge, moonlightOffered,
  openBlockers, screenFor, sessionJob, shownBlockers, startAnywayAnswers,
} from "./play_state.mjs";

const POLL_MS = 2000;
const PREVIEW_MS = 5000;
// Host unreachable: seconds before each retry; the last repeats.
const RETRY_S = [2, 4, 8];
const HOLD_MS = 1000;
// moonshine and sunshine answer pair_failed until Moonlight's request
// arrives; within this window that means "not yet". Once a request took
// the PIN, the host waits up to the same time (play.PAIR_CONFIRM_S) for
// the user to confirm Moonlight's success dialog.
const PAIR_WINDOW_MS = 60000;
const PAIR_RETRY_MS = 2000;
// A done start whose container the sampler has not seen yet stays
// "starting" this long.
const DONE_GRACE_MS = 15000;

const ui = {
  gen: 0,
  root: null,
  ctx: null,
  state: null,
  view: { name: "tiles" },
  locals: new Map(),
  sig: "",
  where: "",
  // The last action's error, kept until the next action or view; the last
  // poll's error, kept until a poll succeeds.
  note: "",
  pollNote: "",
  focusKey: null,
  disposers: [],
  timer: null,
  live: null,
  preview: { sandbox: "", etag: "", canvas: null, message: null, timer: null },
  overlays: [],
  unreachable: null,
};

// -- helpers -------------------------------------------------------------------

function local(name) {
  if (!ui.locals.has(name)) {
    ui.locals.set(name, { job: null, pairings: [], pairedSeen: false, answers: {},
      connect: null, stopping: false, following: false, submitting: false });
  }
  return ui.locals.get(name);
}

function sandboxNamed(name) {
  return ((ui.state && ui.state.sandboxes) || []).find((s) => s.name === name) || null;
}

function session() {
  return (ui.state && ui.state.session) || {};
}

function runningHere(name) {
  const s = session();
  return Boolean(s.running) && s.sandbox === name;
}

function sleep(ms) {
  return new Promise((resolve) => setTimeout(resolve, ms));
}

// A sandbox that follows its client renders at the client's mode: its
// resolution is only the canvas before a connect.
function resolutionLabel(sb) {
  if (sb.dynamic_resolution) return t("Auto");
  if (sb.resolution === "ask") return t("chosen at start");
  return sb.resolution || "";
}

function runTime(since) {
  if (!since) return "";
  const s = Math.max(0, Math.floor(Date.now() / 1000 - since));
  const h = Math.floor(s / 3600);
  const m = Math.floor((s % 3600) / 60);
  return `${h}:${String(m).padStart(2, "0")} h`;
}

function clockTime(epoch) {
  return new Date(epoch * 1000).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });
}

function percent(value) {
  return value === null || value === undefined ? "–" : `${Math.round(value)} %`;
}

function lastLine(job) {
  const log = (job && job.log) || [];
  return log.length ? log[log.length - 1] : "";
}

// The desktop page's warning bar as one line: what runs on the desktop next
// to the session (state.session.desktop_steam, desktop_games).
function desktopWarning(s) {
  const lines = [];
  if (s.desktop_steam) {
    lines.push(t("Desktop Steam uses the same account: restart it after the session."));
  }
  for (const name of s.desktop_games || []) {
    lines.push(t("{name} also runs on the desktop. Quit one side.",
      { name }));
  }
  return lines.join(" ");
}

function shortBlocker(code) {
  switch (code) {
    case "not_set_up": return t("not set up");
    case "no_login": return t("no login");
    case "sandbox_steam_open": return t("Steam open on the desktop");
    case "host_lock": return t("game runs on the desktop");
    case "seat_rule": return t("udev rules outdated");
    case "image_missing": return t("image missing");
    case "busy": return t("busy");
    default: return code;
  }
}

function tileLabel(screen, sandbox) {
  switch (screen.state) {
    case "running":
    case "running_unpaired": return [t("running"), "ok"];
    case "starting": return [t("starting"), "warn"];
    case "error": return [t("start failed"), "error"];
    case "other_session": return [t("not running"), "muted"];
    case "blocked": {
      const first = shownBlockers(openBlockers(sandbox, local(sandbox.name)))[0];
      return [shortBlocker(first ? first.code : ""), "warn"];
    }
    default: return [t("ready"), "muted"];
  }
}

function notes() {
  return [ui.note, ui.pollNote].filter(Boolean).map((text) =>
    el("p", { class: "error note", role: "alert" }, text));
}

function legend(items) {
  return el("footer", { class: "legend" }, items.map(([glyph, text]) =>
    el("span", { class: "legend-item" }, el("span", { class: "glyph" }, glyph), text)));
}

// -- overlays ------------------------------------------------------------------

function setInert() {
  const top = ui.overlays[ui.overlays.length - 1] || null;
  for (const id of ["bar", "play", "manage"]) {
    const node = document.getElementById(id);
    if (node) node.inert = Boolean(top);
  }
  for (const o of ui.overlays) o.node.inert = o !== top;
}

// Shows content as a modal layer above the page and everything opened
// before. Returns the layer; close(layer) removes it.
function openOverlay(content, cls) {
  const node = el("div", { class: `overlay ${cls || ""}`, role: "dialog", "aria-modal": "true" },
    el("div", { class: "overlay-box card" }, content));
  const layer = { node, before: document.activeElement, cleanup: [] };
  ui.overlays.push(layer);
  document.body.append(node);
  setInert();
  focusFirst(node);
  return layer;
}

function closeOverlay(layer) {
  const i = ui.overlays.indexOf(layer);
  if (i < 0) return;
  ui.overlays.splice(i, 1);
  for (const fn of layer.cleanup) fn();
  layer.node.remove();
  setInert();
  const top = ui.overlays[ui.overlays.length - 1];
  if (top) {
    focusFirst(top.node);
  } else if (layer.before && layer.before.isConnected && focusables().includes(layer.before)) {
    focus(layer.before);
  } else if (ui.root) {
    defaultFocus();
  }
}

function setContent(layer, content) {
  // dom.append flattens nested arrays; Element.append would print them.
  append(clear(layer.node.firstChild), content);
  focusFirst(layer.node);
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
  await afterState();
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
    if (!apiFailed(err)) ui.pollNote = err.status === 503 ? "" : String(err.message || err);
    render();
    return;
  }
  ui.pollNote = "";
  await afterState();
}

// Per-sandbox data the state does not hold, fetched for the shown session
// screen only: pairing requests (sunshine) and the stream name.
async function afterState() {
  for (const [name, loc] of ui.locals) {
    const job = loc.job;
    if (!job) continue;
    if (job.state === "running" && !loc.following) follow(name);
    if (job.state === "done" && (runningHere(name) || Date.now() - job.doneAt > DONE_GRACE_MS)) {
      loc.job = null;
    }
  }
  const view = ui.view;
  if (view.name === "session" && runningHere(view.sandbox)) {
    const loc = local(view.sandbox);
    try {
      loc.pairings = session().backend === "sunshine"
        ? await api.get(`session/pairings?sandbox=${encodeURIComponent(view.sandbox)}`) : [];
      if (!loc.connect) {
        loc.connect = await api.get(`session/connect?sandbox=${encodeURIComponent(view.sandbox)}`);
      }
    } catch (err) {
      apiFailed(err);
    }
  }
  render();
}

// -- jobs ----------------------------------------------------------------------

async function follow(name) {
  const loc = local(name);
  const job = loc.job;
  if (!job || loc.following) return;
  loc.following = true;
  try {
    const final = await api.job(job.id, (j) => {
      job.log = j.log;
      patchLive();
    });
    Object.assign(job, { state: final.state, error: final.error, log: final.log });
    if (final.state === "done") job.doneAt = Date.now();
    // Gates that came up between check and run: the state shows them.
    if (final.state === "blocked" && loc.job === job) loc.job = null;
  } catch (err) {
    if (err.status === 404 && loc.job === job) loc.job = null;
    else apiFailed(err);
  } finally {
    loc.following = false;
  }
  await refresh();
}

function answersFor(blockers) {
  const answers = {};
  for (const b of blockers) {
    const field = ANSWER_FOR[b.code];
    if (b.overridable && field && field !== "resolution") answers[field] = true;
  }
  return answers;
}

async function submit(name, kind) {
  const loc = local(name);
  // A second press while the first request is out would only get 409 busy.
  if (loc.submitting) return;
  loc.submitting = true;
  // Answers hold for this one request: a later start asks again, so a
  // desktop Steam reopened since is never closed on an old confirmation.
  const body = { sandbox: name, ...loc.answers };
  loc.answers = {};
  ui.note = "";
  let res;
  try {
    res = await api.post(`session/${kind === "finish_login" ? "finish-login" : kind}`, body);
  } catch (err) {
    loc.submitting = false;
    if (apiFailed(err)) return;
    if (err.code === "blocked" && (kind === "login" || kind === "finish_login")) {
      gatesBlocked(name, err.blockers, kind);
      return;
    }
    // The state was older than the session: another front end continued
    // first, or the login is not on disk yet. The next state says which.
    if (kind === "finish_login" && (err.code === "not_login_session" || err.code === "no_login")) {
      await refresh();
      return;
    }
    if (err.code === "busy") {
      ui.note = t("Another start or stop is running on the host. Try again when it ends.");
    } else if (err.code !== "blocked") {
      ui.note = err.detail || err.message;
    }
    await refresh();
    return;
  }
  loc.submitting = false;
  loc.job = { id: res.job, sandbox: name, kind, state: "running", log: [], error: "" };
  loc.pairedSeen = false;
  loc.connect = null;
  render();
  follow(name);
}

// A streamed login (or its continue into the library) refused by its own
// gates: the state's blockers are a start's. Answered here in steps: a
// resolution first, then one button that answers the rest (a login's close
// Steam, desktop or sandbox); the answers go with that one request.
function gateLabel(answer) {
  switch (answer) {
    case "close_and_login": return t("Close Steam and start the login");
    case "close_and_continue": return t("Close desktop Steam and continue");
    default: return t("Continue anyway");
  }
}

function gatesBlocked(name, blockers, kind) {
  const login = kind === "login";
  const overridable = blockers.every((b) => b.overridable);
  const needsResolution = blockers.some((b) => b.code === "resolution_needed");
  const closes = blockers.filter((b) => b.code !== "resolution_needed");
  const answers = {};
  let layer = null;
  let safe = null;
  const run = () => {
    closeOverlay(layer);
    local(name).answers = answers;
    submit(name, kind);
  };
  const step = () => {
    const picking = overridable && needsResolution && !answers.resolution;
    const listed = answers.resolution ? closes : blockers;
    const actions = [];
    if (picking) {
      actions.push(presetButtons((key) => {
        answers.resolution = key;
        if (closes.length) show(() => setContent(layer, step()));
        else run();
      }));
    } else if (overridable) {
      actions.push(deliberate(el("button", { type: "button", class: "primary", "data-focus": true,
        onclick: () => {
          Object.assign(answers, answersFor(closes));
          run();
        } }, gateLabel(gateAnswer(kind, closes)))));
    }
    const cancel = el("button", { type: "button", "data-focus": true, "data-back": true,
      onclick: () => closeOverlay(layer) }, t("Cancel"));
    actions.push(cancel);
    safe = picking ? null : cancel;
    return [
      el("h2", {}, login ? t("Steam login for {name}", { name }) : t("Continue with your library")),
      listed.map((b) => el("p", {}, blockerText(b.code, b.detail))),
      el("div", { class: "actions" }, actions),
    ];
  };
  // The step that closes Steam starts on Cancel, never on the answer.
  const show = (open) => {
    open();
    if (safe) focus(safe);
  };
  show(() => { layer = openOverlay(step()); });
}

async function stop(name) {
  const loc = local(name);
  // A second full hold while the first stop is out is ignored.
  if (loc.stopping) return;
  loc.stopping = true;
  ui.note = "";
  let res;
  try {
    res = await api.post("session/stop", { sandbox: name });
  } catch (err) {
    loc.stopping = false;
    if (apiFailed(err)) return;
    ui.note = err.code === "busy"
      ? t("Another start or stop is running on the host. Try again when it ends.")
      : err.detail || err.message;
    render();
    return;
  }
  render();
  try {
    const final = await api.job(res.job);
    if (final.state !== "done") ui.note = final.error || t("The session did not stop.");
  } catch (err) {
    apiFailed(err);
  } finally {
    loc.stopping = false;
    loc.connect = null;
  }
  await refresh();
}

// -- actions of the state table ------------------------------------------------

function act(action, name) {
  const loc = local(name);
  const sandbox = sandboxNamed(name);
  switch (action) {
    case "start":
      return submit(name, "start");
    case "confirm_start":
      loc.answers.confirm_desktop_steam = true;
      return submit(name, "start");
    case "always_close":
      loc.answers.confirm_desktop_steam = true;
      loc.answers.always_close_desktop_steam = true;
      return submit(name, "start");
    case "leave_out":
      loc.answers.leave_out_taken_over = true;
      return submit(name, "start");
    case "start_anyway":
      Object.assign(loc.answers, startAnywayAnswers(sandbox, loc));
      return startIfReady(name);
    case "check_again":
      return checkAgain(name);
    case "login":
      loc.answers = {};
      return submit(name, "login");
    case "continue_with_library":
      loc.answers = {};
      return submit(name, "finish_login");
    case "retry":
      return retry(name);
    case "pair":
      return openPinPad(name);
    case "view_other":
      return openSession(session().sandbox);
    case "manage":
      return ui.ctx && ui.ctx.setMode("manage");
    case "cancel":
      return showTiles(name);
    default:
      return undefined;
  }
}

// Starts when nothing is left to ask, else shows what is: the resolution
// picker or the desktop-Steam question.
function startIfReady(name) {
  const sb = sandboxNamed(name);
  if (sb && screenFor(ui.state, sb, local(name)).state === "ready") return submit(name, "start");
  return render();
}

// Runs the gates again with no answers: whatever still applies is asked
// anew. A login asks through its own prompt (gatesBlocked); a failed
// continue left no login session, so it retries as a start.
async function retry(name) {
  const loc = local(name);
  const kind = loc.job ? loc.job.kind : "start";
  loc.job = null;
  loc.answers = {};
  if (kind === "login") return submit(name, "login");
  await refresh();
  return startIfReady(name);
}

async function checkAgain(name) {
  ui.note = "";
  await refresh();
  const sb = sandboxNamed(name);
  if (sb && screenFor(ui.state, sb, local(name)).state === "blocked") {
    ui.note = t("Checked. The reasons above still apply.");
    render();
  }
}

function actionLabel(action, screen) {
  switch (action) {
    case "start": return t("Start");
    case "confirm_start": return t("Close desktop Steam and start");
    case "always_close": return t("Always close");
    case "start_anyway": return t("Start anyway");
    case "leave_out": return t("Start without the taken-over games");
    case "check_again": return t("Check again");
    case "login": return t("Steam login");
    case "continue_with_library": return t("Continue with your library");
    case "retry": return t("Try again");
    case "pair": return screen.state === "running" ? t("Pair a device") : t("Pair this device");
    case "view_other": return t("View {name}", { name: session().sandbox || "" });
    case "manage": return t("Manage");
    case "cancel": return t("Cancel");
    default: return "";
  }
}

// -- navigation ----------------------------------------------------------------

function showTiles(from) {
  if (from) {
    const loc = local(from);
    loc.answers = {};
    // Leaving the error screen dismisses the failure.
    if (loc.job && loc.job.state === "failed") loc.job = null;
    ui.focusKey = `tile:${from}`;
  }
  ui.view = { name: "tiles" };
  ui.note = "";
  render();
}

function openSession(name) {
  if (!name) return;
  ui.view = { name: "session", sandbox: name };
  ui.note = "";
  ui.focusKey = null;
  afterState();
}

// -- tiles ---------------------------------------------------------------------

function tilesModel() {
  return ((ui.state && ui.state.sandboxes) || []).map((sb) => {
    const [label, tone] = tileLabel(screenFor(ui.state, sb, local(sb.name)), sb);
    return { name: sb.name, backend: sb.backend, resolution: resolutionLabel(sb),
      label, tone };
  });
}

function tilesView(model) {
  const grid = el("div", { class: "tiles" });
  for (const tile of model) {
    grid.append(el("button", {
      type: "button", class: "tile", "data-focus": true, "data-key": `tile:${tile.name}`,
      onclick: () => openSession(tile.name),
    },
    el("span", { class: "tile-name" }, tile.name),
    el("span", { class: `tile-state ${tile.tone}` }, tile.label),
    el("span", { class: "tile-meta mono" }, tile.backend),
    el("span", { class: "tile-meta mono" }, tile.resolution)));
  }
  grid.append(el("button", {
    type: "button", class: "tile tile-new", "data-focus": true, "data-key": "tile:+",
    onclick: () => openNewSandbox(),
  }, el("span", { class: "tile-plus", "aria-hidden": "true" }, "+"),
  el("span", { class: "tile-name" }, t("New sandbox"))));
  return [
    grid,
    notes(),
    legend([["A", t("Open")], ["Start", t("Manage")]]),
  ];
}

// -- new sandbox ---------------------------------------------------------------

function openNewSandbox() {
  const input = el("input", { type: "text", name: "name", autocomplete: "off",
    spellcheck: "false", maxlength: "64", "data-focus": true, required: true });
  const error = el("p", { class: "error", role: "alert" });
  let layer = null;
  const created = (name) => setContent(layer, [
    el("h2", {}, t("New sandbox")),
    el("p", {}, t("Sandbox {name} created.", { name })),
    el("div", { class: "actions" },
      el("button", { type: "button", class: "primary", "data-focus": true, onclick: async () => {
        closeOverlay(layer);
        await refresh();
        openSession(name);
        submit(name, "login");
      } }, t("Steam login")),
      el("button", { type: "button", "data-focus": true, "data-back": true,
        onclick: () => closeOverlay(layer) }, t("Later"))),
  ]);
  const form = el("form", { class: "new-sandbox", onsubmit: async (event) => {
    event.preventDefault();
    const name = input.value.trim();
    error.textContent = "";
    try {
      await api.post("sandboxes", { name });
    } catch (err) {
      if (apiFailed(err)) return;
      error.textContent = (err.fields && err.fields.name) || err.detail || err.message;
      return;
    }
    ui.focusKey = `tile:${name}`;
    created(name);
    refresh();
  } },
  el("label", {}, t("Name"), input),
  error,
  el("div", { class: "actions" },
    el("button", { type: "submit", class: "primary", "data-focus": true }, t("Create")),
    el("button", { type: "button", "data-focus": true, "data-back": true,
      onclick: () => closeOverlay(layer) }, t("Cancel"))));
  layer = openOverlay([el("h2", {}, t("New sandbox")), form]);
  focus(input);
}

// -- PIN pad -------------------------------------------------------------------

async function openPinPad(name) {
  const loc = local(name);
  let pairings = loc.pairings;
  try {
    if (session().backend === "sunshine") {
      pairings = await api.get(`session/pairings?sandbox=${encodeURIComponent(name)}`);
    }
    if (!loc.connect) {
      loc.connect = await api.get(`session/connect?sandbox=${encodeURIComponent(name)}`);
    }
  } catch (err) {
    if (apiFailed(err)) return;
  }
  let chosen = pairings.length ? pairings[0].id : "";
  let digits = "";
  let busy = false;
  // Closing the pad ends the wait for Moonlight's request and drops the
  // answer of a pairing still waiting on the host.
  let closed = false;
  const abort = new AbortController();
  const cells = [0, 1, 2, 3].map(() => el("span", { class: "pin-cell mono" }));
  const status = el("p", { class: "pin-status", role: "status" });
  const keys = [];

  const show = () => {
    cells.forEach((cell, i) => { cell.textContent = digits[i] || ""; });
    for (const k of keys) k.disabled = busy;
  };
  const press = (d) => {
    if (busy || digits.length >= 4) return;
    digits += d;
    show();
    if (digits.length === 4) send();
  };
  const erase = () => {
    if (busy) return;
    digits = digits.slice(0, -1);
    show();
  };

  async function send() {
    busy = true;
    status.textContent = t("Pairing …");
    show();
    const deadline = Date.now() + PAIR_WINDOW_MS;
    let text = "";
    for (;;) {
      try {
        const res = await api.post("session/pair", { sandbox: name, pin: digits, pairing_id: chosen },
          { signal: abort.signal });
        if (res.paired) {
          loc.pairedSeen = true;
          text = t("Paired. Moonlight can stream now.");
        } else {
          text = t("Pairing did not complete. Start it again in Moonlight.");
        }
        break;
      } catch (err) {
        if (err.name === "AbortError") return;
        if (apiFailed(err)) {
          text = t("The host does not answer.");
          break;
        }
        if (err.code === "pair_failed" && Date.now() < deadline && !closed) {
          status.textContent = t("Waiting for Moonlight's request …");
          await sleep(PAIR_RETRY_MS);
          continue;
        }
        if (err.code === "pair_failed") {
          text = t("No pairing request arrived. Select the host in Moonlight first.");
        } else if (err.code === "invalid") {
          text = t("Enter the four digits Moonlight shows.");
        } else {
          text = err.detail || err.message;
        }
        break;
      }
    }
    busy = false;
    digits = "";
    status.textContent = text;
    show();
    render();
  }

  const key = (label, onclick, cls) => {
    const b = el("button", { type: "button", class: `pin-key ${cls || ""}`, "data-focus": true, onclick },
      label);
    keys.push(b);
    return b;
  };
  const pad = el("div", { class: "pin-pad" },
    ["1", "2", "3", "4", "5", "6", "7", "8", "9"].map((d) => key(d, () => press(d))),
    key(t("Clear"), () => { if (!busy) { digits = ""; show(); } }, "pin-wide"),
    key("0", () => press("0")),
    key(t("Delete"), erase, "pin-wide"));

  const requests = pairings.length ? el("div", { class: "pin-requests" },
    el("p", { class: "muted" }, t("Waiting requests")),
    pairings.map((p) => {
      const b = el("button", {
        type: "button", class: "pin-request", "data-focus": true,
        "aria-pressed": p.id === chosen ? "true" : "false",
        onclick: () => {
          chosen = p.id;
          for (const node of requests.querySelectorAll(".pin-request")) {
            node.setAttribute("aria-pressed", node === b ? "true" : "false");
          }
        },
      }, el("span", {}, p.name || t("Unnamed device")), el("span", { class: "muted mono" }, p.address));
      return b;
    })) : null;

  const onKey = (event) => {
    if (event.altKey || event.ctrlKey || event.metaKey) return;
    if (/^[0-9]$/.test(event.key)) {
      event.preventDefault();
      press(event.key);
    } else if (event.key === "Backspace") {
      event.preventDefault();
      erase();
    }
  };
  document.addEventListener("keydown", onKey);

  const stream = loc.connect ? loc.connect.name : name;
  const layer = openOverlay([
    el("h2", {}, t("Pair a device")),
    el("p", {}, t("Select {name} in Moonlight and enter the PIN it shows.", { name: stream })),
    requests,
    el("div", { class: "pin-body" },
      pad,
      el("div", { class: "pin-side" },
        el("div", { class: "pin-cells" }, cells),
        el("p", { class: "hint" }, t("Then confirm Moonlight's dialog with A.")),
        status)),
    el("div", { class: "actions" },
      el("button", { type: "button", "data-focus": true, "data-back": true,
        onclick: () => closeOverlay(layer) }, t("Close"))),
  ], "pin");
  layer.cleanup.push(() => {
    closed = true;
    abort.abort();
    document.removeEventListener("keydown", onKey);
  });
  show();
  focus(keys[0]);
}

// -- session screen ------------------------------------------------------------

function presetButtons(onPick) {
  return el("div", { class: "presets" }, Object.entries(RESOLUTION_PRESETS).map(([key, [w, h, r]]) =>
    el("button", { type: "button", "data-focus": true, "data-key": `preset:${key}`,
      onclick: () => onPick(key) },
    el("span", {}, key), el("span", { class: "muted mono" }, `${w}x${h}@${r}`))));
}

function sessionModel(name) {
  const sb = sandboxNamed(name);
  if (!sb) return null;
  const loc = local(name);
  const screen = screenFor(ui.state, sb, loc);
  const s = session();
  const model = { name, screen, backend: sb.backend, resolution: resolutionLabel(sb),
    stopping: loc.stopping, answers: loc.answers };
  if (screen.state === "blocked") {
    model.blockers = shownBlockers(openBlockers(sb, loc)).map((b) => [b.code, b.detail]);
  }
  if (screen.state === "running_unpaired") model.waiting = loc.pairings.map((p) => p.name);
  if (screen.state === "running" || screen.state === "running_unpaired") {
    model.stream = loc.connect ? loc.connect.name : "";
    model.app = loc.connect ? loc.connect.app : "";
  }
  if (screen.state === "other_session") {
    model.other = s.sandbox;
    model.since = s.since ? clockTime(s.since) : "";
  }
  if (screen.state === "error" || screen.state === "starting") {
    const job = loc.job || sessionJob(ui.state, name);
    model.kind = job ? job.kind : "start";
  }
  if (screen.state === "error") {
    model.error = loc.job.error || "";
    model.log = (loc.job.log || []).slice(-20);
  }
  return model;
}

// The answers that close a Steam (desktop or sandbox) and the continue that
// ends the login stream take no activation left over from the press that
// opened their screen (focus.deliberate).
const DESTRUCTIVE = ["confirm_start", "always_close", "start_anyway", "continue_with_library"];

// Starts the stream in Moonlight for Android, which finds the host by name
// among its paired computers.
function moonlightButton(bridge, model, cls) {
  return el("button", { type: "button", class: cls, "data-focus": true,
    "data-key": "moonlight", "data-main": cls.includes("primary") ? "" : null,
    onclick: () => bridge.postMessage(JSON.stringify({ name: model.stream, app: model.app })) },
  t("Open in Moonlight"));
}

function mainButton(action, screen, name, cls) {
  const button = el("button", { type: "button", class: cls, "data-focus": true, "data-key": action,
    "data-main": cls.includes("primary") ? "" : null, onclick: () => act(action, name) },
  actionLabel(action, screen));
  return DESTRUCTIVE.includes(action) ? deliberate(button) : button;
}

function statusLine(model) {
  const st = model.screen.state;
  if (st === "running" || st === "running_unpaired") return [t("running"), "ok"];
  if (st === "starting") return [t("starting"), "warn"];
  if (st === "error") return [t("start failed"), "error"];
  if (st === "blocked") return [t("blocked"), "warn"];
  if (st === "other_session") return [t("not running"), "muted"];
  return [t("ready"), "muted"];
}

function stats() {
  const game = el("p", { class: "game" });
  const fps = el("p", { class: "mono" });
  const load = el("p", { class: "mono" });
  ui.live.stats = { game, fps, load };
  return el("div", { class: "stats" }, game, fps, load);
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
  const { name, screen } = model;
  const out = [];
  switch (screen.state) {
    case "ready":
      out.push(el("p", { class: "mono muted" }, `${model.backend} · ${model.resolution}`));
      if (model.answers.resolution) out.push(el("p", {}, t("Resolution: {value}", { value: model.answers.resolution })));
      break;
    case "resolution_needed":
      out.push(el("p", {}, blockerText("resolution_needed", "")));
      out.push(presetButtons((key) => {
        local(name).answers.resolution = key;
        ui.focusKey = "start";
        render();
      }));
      break;
    case "question":
      out.push(el("p", {}, blockerText(screen.question, "")));
      break;
    case "blocked":
      out.push(el("ul", { class: "reasons" }, model.blockers.map(([code, detail]) =>
        el("li", {}, blockerText(code, detail)))));
      break;
    case "starting": {
      const line = el("p", { class: "mono muted job-line" });
      ui.live.jobLine = line;
      out.push(el("p", {}, model.kind === "login"
        ? t("Starting the Steam login …") : t("Starting the session …")));
      out.push(line);
      out.push(el("p", { class: "muted" }, t("B leaves this screen; the start goes on.")));
      break;
    }
    case "running_unpaired":
    case "running": {
      out.push(el("div", { class: "live" }, previewBox(name), stats()));
      const warning = desktopWarning(session());
      if (warning) out.push(el("p", { class: "warn" }, warning));
      if (screen.state === "running_unpaired") {
        out.push(el("p", {}, t("A device waits for pairing: {names}", { names: model.waiting.join(", ") })));
      } else if (model.stream) {
        out.push(el("p", { class: "connect" }, t("Choose in Moonlight: {name}", { name: model.stream })));
      }
      break;
    }
    case "other_session":
      out.push(el("p", {}, t("{name} is streaming right now.", { name: model.other })));
      if (model.since) out.push(el("p", { class: "muted" }, t("Since {time}.", { time: model.since })));
      break;
    case "error":
      out.push(el("p", {}, model.kind === "login" ? t("The Steam login did not start.")
        : t("The session did not start.")));
      if (model.error) out.push(el("p", { class: "error mono" }, model.error));
      if (model.log.length) {
        out.push(el("details", { class: "log" },
          el("summary", { "data-focus": true, "data-key": "log" }, t("Last log lines")),
          el("pre", { class: "mono" }, model.log.join("\n"))));
      }
      break;
    default:
      break;
  }
  return out;
}

function sessionView(model) {
  const { name, screen } = model;
  ui.live = { since: null, stats: null, jobLine: null };
  const [label, tone] = statusLine(model);
  const since = el("span", { class: "run-time mono" });
  if (screen.state === "running" || screen.state === "running_unpaired") ui.live.since = since;
  const head = el("div", { class: "session-head" },
    el("button", { type: "button", class: "back", "data-focus": true, "data-back": true,
      "data-key": "back", onclick: () => showTiles(name) }, `‹ ${name}`),
    el("span", { class: `state-label ${tone}` }, label),
    since);

  const actions = el("div", { class: "actions" });
  const bridge = moonlightBridge(globalThis);
  const moonlight = moonlightOffered(screen, { name: model.stream, app: model.app }, bridge);
  for (const [action, cls] of actionRow(screen, moonlight)) {
    actions.append(action === "moonlight" ? moonlightButton(bridge, model, cls)
      : mainButton(action, screen, name, cls));
  }
  const parts = [head, el("div", { class: "session-body" }, body(model)), actions];
  const items = [["A", t("Select")], ["B", t("Back")]];
  if (screen.state === "running" || screen.state === "running_unpaired") {
    const stopBtn = el("button", { type: "button", class: "stop danger", "data-focus": true,
      "data-key": "stop", disabled: model.stopping },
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

function patchLive() {
  const live = ui.live;
  if (!live) return;
  const s = session();
  if (live.since) live.since.textContent = runTime(s.since);
  if (live.stats) {
    live.stats.game.textContent = s.game ? s.game.name : t("No game running");
    const fps = s.perf && s.perf.fps;
    live.stats.fps.textContent = fps === null || fps === undefined ? "– FPS" : `${Math.round(fps)} FPS`;
    live.stats.load.textContent = `GPU ${percent(s.gpu && s.gpu.util_pct)}   CPU ${percent(s.host && s.host.cpu_pct)}`;
  }
  if (live.jobLine && ui.view.name === "session") {
    const loc = local(ui.view.sandbox);
    live.jobLine.textContent = lastLine(loc.job);
  }
}

// -- preview -------------------------------------------------------------------

function previewWanted() {
  const p = ui.preview;
  return Boolean(p.canvas && p.canvas.isConnected) && document.visibilityState === "visible"
    && ui.view.name === "session" && runningHere(p.sandbox) && shown(ui.gen);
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

// Fetched with the last ETag; a 304 keeps the frame. Drawn on a canvas:
// the CSP allows no blob: or data: image source.
async function loadPreview() {
  const p = ui.preview;
  if (!previewWanted()) return;
  const name = p.sandbox;
  const headers = p.etag ? { "If-None-Match": p.etag } : {};
  let resp;
  try {
    resp = await fetch(`/api/v1/session/preview.png?sandbox=${encodeURIComponent(name)}`,
      { headers, cache: "no-store", credentials: "same-origin" });
  } catch {
    return;
  }
  if (resp.status === 401) {
    location.assign("/login");
    return;
  }
  // The screen may have changed while the request was out.
  const canvas = p.canvas;
  if (resp.status === 304 || name !== p.sandbox || !canvas) return;
  if (!resp.ok) {
    const data = await resp.json().catch(() => null);
    const reason = data && data.error && data.error.detail;
    p.etag = "";
    canvas.hidden = true;
    const text = reason === "off" ? t("Preview is off")
      : reason === "getting_ready"
        ? t("Steam is getting ready. The first start can take several minutes.")
        : "";
    p.message.hidden = !text;
    p.message.textContent = text;
    if (p.box) p.box.hidden = !text;
    return;
  }
  let bitmap;
  try {
    bitmap = await createImageBitmap(await resp.blob());
  } catch {
    return;
  }
  if (canvas !== p.canvas) {
    bitmap.close();
    return;
  }
  canvas.width = bitmap.width;
  canvas.height = bitmap.height;
  canvas.getContext("2d").drawImage(bitmap, 0, 0);
  bitmap.close();
  p.etag = resp.headers.get("ETag") || "";
  canvas.hidden = false;
  p.message.hidden = true;
  if (p.box) p.box.hidden = false;
}

// -- render --------------------------------------------------------------------

function defaultFocus() {
  const root = ui.root;
  if (!root) return;
  const items = focusables(root);
  // The question that closes the desktop Steam starts on its way out:
  // Enter or A right after the tile must not answer it.
  const question = findKey("confirm_start") && (findKey("cancel") || findKey("back"));
  const pick = question
    || items.find((n) => n.hasAttribute("data-main"))
    || items.find((n) => n.closest(".session-body"))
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
    if (!model) {
      ui.view = { name: "tiles" };
    }
  }
  if (ui.view.name === "tiles") model = tilesModel();
  const sig = JSON.stringify([ui.view, ui.note, ui.pollNote, model]);
  if (sig === ui.sig && root.firstChild) {
    patchLive();
    schedulePreview();
    return;
  }
  ui.sig = sig;

  // Focus stays on its control while the screen keeps its state; a new
  // state starts on its main action.
  const where = ui.view.name === "session" ? `${ui.view.sandbox}:${model.screen.state}` : "tiles";
  // The first screen after mount takes focus even from the bar's switch,
  // which the shell focuses while Play has no control yet.
  const first = ui.where === "";
  const active = document.activeElement;
  const pageHadFocus = !ui.overlays.length
    && (first || !active || active === document.body || root.contains(active));
  const kept = where === ui.where && root.contains(active) ? active.dataset.key : null;
  const key = ui.focusKey || kept;
  ui.focusKey = null;
  ui.where = where;

  for (const dispose of ui.disposers) dispose();
  ui.disposers = [];
  ui.live = null;
  append(clear(root), ui.view.name === "session" ? sessionView(model) : tilesView(model));
  root.dataset.view = ui.view.name;
  patchLive();

  if (pageHadFocus) {
    const target = findKey(key);
    if (target) focus(target);
    else defaultFocus();
  }
  if (ui.view.name === "session" && runningHere(ui.view.sandbox)) {
    loadPreview();
    schedulePreview();
  } else if (!runningHere(ui.preview.sandbox)) {
    // The next session starts without the last one's frame.
    ui.preview.canvas = null;
  }
}

// -- mount ---------------------------------------------------------------------

// A streamed login asked for from Manage (Sandboxes): Play opens that
// sandbox's session screen and submits the login on its next mount.
let pendingLogin = "";

export function loginOnPlay(name) {
  pendingLogin = name;
}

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
  const login = pendingLogin;
  pendingLogin = "";
  // Play left again while the first poll was out: no login.
  if (login && shown(gen) && sandboxNamed(login)) {
    openSession(login);
    act("login", login);
  }
}

document.addEventListener("visibilitychange", () => {
  clearTimeout(ui.timer);
  if (document.visibilityState === "visible" && shown(ui.gen) && !ui.unreachable) poll(ui.gen);
});

registerPlay(mount);
