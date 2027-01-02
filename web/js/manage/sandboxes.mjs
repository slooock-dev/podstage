// Sandboxes page: left the sandboxes with their state, right the chosen one
// with one main button (start it, show its session, sign in to Steam) and its
// settings (sandbox_settings.mjs). With one sandbox there is no list.
//
// GET state every POLL_MS; GET sandboxes again when the config revision or
// the running sessions move, and every LIST_MS for the login state (files
// in the sandbox, no config change). Everything is patched in place: a poll
// moves no focus and takes nothing that is being typed. A list read that
// crossed a write of this page is dropped. A failed read keeps what stands.
//
// Every rule is the host's: the page sends values and shows the refusals.
// What runs as a job is in sandbox_actions.mjs. A measurement holds the lane
// of every maintenance job (a delete, an image build), so it runs at its
// button only; the page shows the last one the host knows. Names and paths
// from the host reach the page as text nodes only.

import { ApiError, api } from "../api.mjs";
import { el } from "../dom.mjs";
import { focus, focusables } from "../focus.mjs";
import { t } from "../i18n.mjs";
import { sessionOf } from "../play_state.mjs";
import { drawPreview } from "../preview.mjs";
import { withQuestions } from "./addgames.mjs";
import { refusal, sandboxActions } from "./sandbox_actions.mjs";
import { openDelete, openNew, openRename } from "./sandbox_dialogs.mjs";
import { lineOf, mainOf, sizesAfter, stateOf } from "./sandbox_model.mjs";
import { act, settingsView } from "./sandbox_settings.mjs";
import { openOn } from "./session.mjs";
import { every, registerPage } from "./shell.mjs";
import { button, enc, sizeText } from "./util.mjs";

const POLL_MS = 2000;
const LIST_MS = 10000;
const THUMB_MS = 10000;
// The colours of the letter tiles (.m-sb-tile in manage.css).
const TILES = 4;

const ui = {
  content: null,
  ctx: null,
  list: [],
  // The chosen sandbox; it stays when another page was shown in between.
  name: "",
  state: null,
  rev: null,
  sessionKey: "",
  listedAt: 0,
  // Counts this page's writes: a list read before one is older than it.
  writes: 0,
  saving: Promise.resolve(),
  library: null,
  games: null,
  // name -> the host's last measurement, null without one.
  sizes: new Map(),
  // name -> when its changes to games were discarded, in host seconds.
  discarded: new Map(),
  // name -> kind of the job this page sent and still follows.
  busy: new Map(),
  // Sandboxes whose start or sign-in is asked about or under way.
  asking: new Set(),
  note: { name: "", text: "", error: false },
  pollError: "",
  advanced: false,
  entries: new Map(),
  view: null,
  f: null,
};

const box = (name = ui.name) => ui.list.find((sb) => sb.name === name) || null;

// A line under the head. One about another sandbox than the one shown says
// which.
function say(name, text, error) {
  ui.note = { name, text, error: Boolean(error) };
  update();
}

// -- the list ------------------------------------------------------------------

// An entry of the list. The chosen one is where Back leads from the settings.
function entry(name) {
  const letter = el("span", {}, name.slice(0, 1).toUpperCase());
  const canvas = el("canvas", { width: "1280", height: "800", hidden: true });
  const state = el("span", { class: "m-sb-state" });
  const node = el("button", { type: "button", class: "m-sb-item", "data-focus": true,
    "data-action": "sandboxes.pick", "data-key": `box:${name}`, onclick: () => {
      choose(name);
      focus(node);
    } },
  el("span", { class: `m-sb-tile m-sb-tile-${ui.entries.size % TILES}`, "aria-hidden": "true" }, letter, canvas),
  el("span", { class: "m-sb-text" }, el("span", { class: "m-sb-title" }, name), state));
  return { node, letter, canvas, state, cache: { etag: "" } };
}

function drawList() {
  const f = ui.f;
  f.side.hidden = ui.list.length < 2;
  for (const name of Array.from(ui.entries.keys())) {
    if (!box(name)) ui.entries.delete(name);
  }
  for (const sb of ui.list) {
    if (!ui.entries.has(sb.name)) ui.entries.set(sb.name, entry(sb.name));
    const e = ui.entries.get(sb.name);
    const [label, tone] = stateOf(sb, ui.state, ui.busy.get(sb.name));
    e.state.textContent = label;
    e.state.className = `m-sb-state ${tone}`;
    const chosen = sb.name === ui.name;
    if (chosen) e.node.setAttribute("aria-current", "true");
    else e.node.removeAttribute("aria-current");
    e.node.toggleAttribute("data-back", chosen);
    if (!previewOf(sb.name)) showFrame(e, false);
  }
  const nodes = [...ui.list.map((sb) => ui.entries.get(sb.name).node), f.add];
  const shown = Array.from(f.side.children);
  if (nodes.length !== shown.length || nodes.some((n, i) => n !== shown[i])) f.side.replaceChildren(...nodes);
}

const previewOf = (name) => {
  const s = sessionOf(ui.state, name);
  return Boolean(s && s.preview === "ready");
};

function showFrame(e, on) {
  if (!on) e.cache.etag = "";
  e.canvas.hidden = !on;
  e.letter.hidden = on;
}

// The pictures of the running sessions. missing: only those without one yet.
async function thumbs(missing) {
  if (!ui.f || ui.f.side.hidden) return;
  for (const [name, e] of ui.entries) {
    if (!previewOf(name) || (missing && !e.canvas.hidden)) continue;
    const got = await drawPreview(e.cache, name, e.canvas, () => e.node.isConnected && previewOf(name));
    if (got !== "kept") showFrame(e, got === "drawn");
  }
}

// -- the chosen sandbox --------------------------------------------------------

function choose(name) {
  if (name === ui.name || !box(name)) return;
  // A change the host refused goes with the settings that show it.
  const refused = ui.view ? ui.view.refused() : "";
  if (refused) ui.note = { name: ui.name, text: refused, error: true };
  else if (ui.note.name !== name) ui.note = { name: "", text: "", error: false };
  ui.name = name;
  update();
  ui.f.head.scrollIntoView({ block: "nearest" });
}

// Where the focus goes when what held it is gone.
function focusChosen() {
  const e = ui.entries.get(ui.name);
  const items = focusables(ui.content);
  focus(e && items.includes(e.node) ? e.node : items.includes(ui.f.main) ? ui.f.main : items[0]);
}

// The main buttons by what they do (mainOf), one of them shown at a time.
// Only the page of a local session has the sign-in on the host's screen.
function mainButtons(local) {
  const one = (text, run, attrs) => act(text, "primary", () => run(ui.name), { "data-key": "main", ...attrs });
  return new Map([
    ["show", one(t("Show session"), show, { "data-action": "sandboxes.show_session" })],
    ["start", one(t("Start"), actions.start, { "data-action": "session.start" })],
    local ? ["host_login", one(t("Sign in to Steam"), actions.hostLogin, { "data-action": "sandboxes.host_login" })]
      : ["login", one(t("Sign in to Steam"), actions.login, { "data-action": "session.login" })],
  ]);
}

function show(name) {
  openOn(name);
  ui.ctx.show("session");
}

function drawChosen(sb) {
  const f = ui.f;
  f.title.textContent = sb.name;
  const [label, tone] = stateOf(sb, ui.state, ui.busy.get(sb.name));
  f.tag.textContent = label;
  f.tag.className = `m-tag m-tag-${tone}`;
  f.line.textContent = lineOf(sb, ui.state);
  const kind = mainOf(sb, ui.state, ui.ctx.local);
  for (const [name, node] of f.mains) node.hidden = name !== kind;
  f.main = f.mains.get(kind);
  if (!ui.view || ui.view.name !== sb.name) {
    ui.view = { name: sb.name, ...settingsView(viewOf(sb.name)) };
    f.settings.replaceChildren(ui.view.node);
    loadSizes(sb.name);
  }
  ui.view.update();
}

function draw() {
  const f = ui.f;
  if (!box()) ui.name = ui.list.length ? ui.list[0].name : "";
  const sb = box();
  drawList();
  f.addAlone.hidden = ui.list.length !== 1;
  f.head.hidden = f.settings.hidden = !sb;
  f.none.hidden = Boolean(sb) || ui.rev === null;
  const { name, text, error } = ui.note;
  const said = name && name !== ui.name && text ? `${name}: ${text}` : text;
  f.status.textContent = ui.pollError || said;
  f.status.className = `m-sb-said ${ui.pollError || error ? "error" : "muted"}`;
  if (sb) drawChosen(sb);
}

// Draws what the page knows. A control that left with the focus hands it to
// the one of the same key; when its sandbox is gone, to the one chosen now.
function update() {
  if (!ui.f || !ui.content.isConnected) return;
  const active = document.activeElement;
  const key = ui.content.contains(active) ? active.dataset.key : undefined;
  const gone = !box();
  draw();
  if (key === undefined) return;
  const items = focusables(ui.content);
  if (items.includes(document.activeElement)) return;
  const again = gone ? null : items.find((n) => n.dataset.key === key);
  if (again) focus(again);
  else focusChosen();
}

// -- reading -------------------------------------------------------------------

async function loadList() {
  const { writes } = ui;
  const list = (await api.get("sandboxes")).sandboxes;
  if (writes !== ui.writes) return false;
  const names = new Set(list.map((sb) => sb.name));
  ui.list = list;
  ui.listedAt = Date.now();
  for (const name of Array.from(ui.sizes.keys())) {
    if (!names.has(name)) ui.sizes.delete(name);
  }
  return true;
}

async function refresh() {
  try {
    ui.state = await api.get("state");
    const sessionKey = ui.state.sessions.map((s) => s.sandbox).join(",");
    const moved = ui.state.config_rev !== ui.rev || sessionKey !== ui.sessionKey;
    if ((moved || Date.now() - ui.listedAt >= LIST_MS) && await loadList()) {
      ui.rev = ui.state.config_rev;
      ui.sessionKey = sessionKey;
    }
    ui.pollError = "";
  } catch (err) {
    ui.pollError = err.status === 503 ? "" : refusal(err);
  }
  update();
  thumbs(true);
}

// The installed games and the own ones, once per visit: the names of what can
// start with a session, and how many there are. Without them the rows show
// what the sandbox holds.
async function loadGames() {
  const [library, games] = await Promise.allSettled([api.get("steam/library"), api.get("games")]);
  if (library.value) ui.library = library.value.apps;
  if (games.value) ui.games = games.value.games;
  update();
}

async function readLibrary() {
  try {
    ui.library = (await api.get("steam/library")).apps;
    return ui.library;
  } catch (err) {
    say(ui.name, refusal(err), true);
    return null;
  }
}

async function loadSizes(name) {
  if (ui.sizes.has(name)) return;
  ui.sizes.set(name, null);
  let sizes = null;
  try {
    sizes = await api.get(`sandboxes/${enc(name)}/sizes`);
  } catch {
    // Not measured since the service started.
    return;
  }
  ui.sizes.set(name, sizes);
  update();
}

const sizesOf = (name) => sizesAfter(ui.sizes.get(name) || null, ui.discarded.get(name));

// -- writing -------------------------------------------------------------------

// Puts the host's row of a sandbox in the place of the one called `old`.
function took(row, old = row.name) {
  ui.writes += 1;
  ui.list = box(old) ? ui.list.map((sb) => (sb.name === old ? row : sb)) : [...ui.list, row];
}

// One change of a sandbox, after the ones before it: two answers could else
// arrive the other way round.
function save(name, change) {
  const sent = ui.saving.then(async () => {
    ui.writes += 1;
    if (change.patch) {
      took(await api.patch(`sandboxes/${enc(name)}`, change.patch));
      return;
    }
    // The list shows what started before: that it goes is no question.
    const done = await withQuestions((confirm) => api.patch(`sandboxes/${enc(name)}/games/${enc(change.game)}`,
      { autostart: change.autostart, confirm }), change.game, change.autostart ? ["autostart_moves"] : []);
    if (!done) throw new ApiError(409, { code: "declined", detail: t("Not changed.") });
    took({ ...box(name), autostart_game: change.autostart ? change.game : null, autostart_app: undefined });
  });
  ui.saving = sent.catch(() => {});
  return sent;
}

// What the settings of one sandbox need of the page. A save that is still out
// when the sandbox goes finds it as it was.
function viewOf(name) {
  let known = box(name);
  return {
    local: ui.ctx.local,
    box: () => {
      known = box(name) || known;
      return known;
    },
    state: () => ui.state,
    library: () => ui.library,
    games: () => ui.games,
    sizes: () => sizesOf(name),
    sent: () => ui.busy.get(name) || "",
    advanced: (open) => {
      if (open !== undefined) ui.advanced = open;
      return ui.advanced;
    },
    readLibrary,
    save: (change) => save(name, change),
    redraw: update,
    say: (text) => say(name, text, true),
    finish: () => actions.finish(name),
    measure: () => actions.measure(name),
    discard: () => actions.discard(name),
    hostLogin: () => actions.hostLogin(name),
    rename: () => openRename({ sb: box(name), renamed: (row) => renamed(name, row) }),
    remove: () => openDelete({ sb: box(name), size: sizeOf(name, "home"),
      remove: (withData) => actions.remove(name, withData) }),
  };
}

function sizeOf(name, what) {
  const sizes = sizesOf(name);
  return sizes && sizes[what] !== null ? sizeText(sizes[what]) : t("not measured");
}

function created(row) {
  took(row);
  ui.name = row.name;
  say(row.name, t("Sandbox {name} created.", { name: row.name }));
  focusChosen();
  refresh();
}

function renamed(old, row) {
  for (const map of [ui.sizes, ui.discarded]) {
    if (map.has(old)) map.set(row.name, map.get(old));
    map.delete(old);
  }
  took(row, old);
  ui.name = row.name;
  say(row.name, t("'{old}' is now '{name}'.", { old, name: row.name }));
  refresh();
}

const actions = sandboxActions({ ui, box, say, update, refresh, sizeOf });

// -- mount ---------------------------------------------------------------------

function mount(content, ctx) {
  Object.assign(ui, { content, ctx, state: null, rev: null, sessionKey: "", listedAt: 0, list: [],
    library: null, games: null, sizes: new Map(), note: { name: "", text: "", error: false },
    pollError: "", advanced: false, entries: new Map(), view: null });
  const openAdd = () => openNew({ local: ctx.local, created });
  const add = (text, cls) => button(text, cls, openAdd, { "data-action": "sandboxes.add", "data-key": "new" });
  const f = {};
  f.add = add([el("span", { "aria-hidden": "true" }, "+ "), t("New sandbox")], "m-sb-new");
  f.addAlone = add(t("New sandbox"), "");
  f.side = el("nav", { class: "m-sb-list", "aria-label": t("Sandboxes"), hidden: true });
  f.title = el("h1", { class: "m-wrap" });
  f.tag = el("span");
  f.line = el("p", { class: "m-sb-line" });
  f.status = el("p", { class: "m-sb-said", role: "status" });
  f.mains = mainButtons(ctx.local);
  f.main = null;
  f.head = el("div", { class: "m-sb-head" },
    el("div", { class: "m-sb-who" }, el("div", { class: "m-row" }, f.title, f.tag), f.line),
    el("div", { class: "m-actions" }, f.addAlone, Array.from(f.mains.values())));
  f.settings = el("div");
  f.none = el("div", { class: "m-panel", hidden: true }, el("h1", {}, t("Sandboxes")),
    el("p", { class: "placeholder" }, t("No sandbox yet.")),
    el("div", { class: "m-actions" }, add(t("New sandbox"), "primary")));
  ui.f = f;
  f.head.hidden = true;
  content.append(el("div", { class: "m-sb" }, f.side,
    el("div", { class: "m-sb-main", "data-focus-column": true }, f.head, f.none, f.status, f.settings)));
  every(content, POLL_MS, refresh);
  every(content, THUMB_MS, () => thumbs(false));
  loadGames();
}

registerPage("sandboxes", mount);
