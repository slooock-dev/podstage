// Entry module of the signed-in page: loads hello and the catalog, picks the
// mode and renders it. Play is the sofa view (large text, gamepad); Manage
// mirrors the desktop window. Each mode has its root in index.html; the bar
// above both holds the switch between them.
//
// Pages register themselves: registerPlay(fn) and registerManage(name, fn),
// fn(root, ctx) rendering into root. ctx: {hello, local, mode, setMode};
// Manage pages also get {page, pages, show(name)}. local is true in a local
// web session (state.caller): only then may a page show an action that needs
// the host's desktop.
//
// A device that only plays (state.right) has no Manage: no switch, and an
// address into Manage shows Play with one line. The host refuses such a
// device whatever the page shows; the right is read with every state answer,
// so a page that is open follows a change.

import { api, report } from "./api.mjs";
import { append, clear, el } from "./dom.mjs";
import { bindKeys, focus, focusFirst } from "./focus.mjs";
import { bindGamepad, connected, onMenu } from "./gamepad.mjs";
import { browserLang, codeText, loadCatalog, pickLang, t } from "./i18n.mjs";
// Register themselves through registerPlay and registerManage below.
import "./play.mjs";
import { closeDialogs } from "./manage/shell.mjs";

// Counts what was put on screen and what the person opened: the first run's
// jump holds only while it has not moved.
let views = 0;

// A choice of the person that may show nothing new, as the button of the
// page already shown.
export function chose() {
  views += 1;
}

const MODE_KEY = "podstage.mode";
const MODES = ["play", "manage"];
const GUIDE =
  "https://github.com/slooock-dev/podstage/blob/main/docs/migrating-with-an-agent.md";

// Kept on a function declaration: those exist before any module body runs,
// so a page module that imports this one and is itself imported from here
// can register at its top level. A top-level const would not exist yet
// (temporal dead zone) and the page would throw on import.
function registry() {
  if (!registry.store) registry.store = { play: null, manage: new Map(), quit: null, first: null };
  return registry.store;
}

export function registerPlay(fn) {
  registry().play = fn;
}

export function registerManage(name, fn) {
  registry().manage.set(name, fn);
}

export function registerQuit(fn) {
  registry().quit = fn;
}

export function registerFirstRun(fn) {
  registry().first = fn;
}

// The stored choice, else Play on a touch screen or with a gamepad, else
// Manage.
export function pickMode() {
  let saved = null;
  try {
    saved = localStorage.getItem(MODE_KEY);
  } catch {
    // Storage disabled: no stored choice.
  }
  if (MODES.includes(saved)) return saved;
  if (matchMedia("(pointer: coarse)").matches || connected()) return "play";
  return "manage";
}

function failed(root, err) {
  report(err);
  clear(root).append(el("p", { class: "error", role: "alert" }, String(err && err.message || err)));
}

// Resolves once fn has rendered (after its promise, for an async page).
function run(root, fn, ctx) {
  return Promise.resolve()
    .then(() => fn(root, ctx))
    .catch((err) => failed(root, err));
}

function renderPlay(root, ctx) {
  clear(root);
  const fn = registry().play;
  return fn ? run(root, fn, ctx) : Promise.resolve();
}

// Play starts on the page's first control, never on the bar's switch: the
// press that wakes a gamepad must not leave Play. The switch only when the
// page has no control.
function focusPlay(root) {
  if (root.hidden || root.contains(document.activeElement)) return;
  if (!focusFirst(root)) focus(document.getElementById("mode-switch"));
}

function renderManage(root, ctx, name) {
  views += 1;
  clear(root);
  const pages = registry().manage;
  const page = pages.has(name) ? name : pages.keys().next().value;
  if (page === undefined) return;
  run(root, pages.get(page), {
    ...ctx,
    page,
    pages: Array.from(pages.keys()),
    show: (next) => renderManage(root, ctx, next),
  });
}

function renderBar({ hello, plays }, mode, setMode) {
  const other = mode === "play" ? "manage" : "play";
  const label = other === "play" ? t("Back to Play") : t("Manage");
  // A host named like the program (the default) adds nothing to the brand.
  const host = hello && hello.host && hello.host.trim().toLowerCase() !== "podstage" ? hello.host : "";
  append(clear(document.getElementById("bar")), [
    el("span", { class: "brand" }, "podstage"),
    host ? el("span", { class: "host" }, host) : null,
    plays ? null : el("button", {
      id: "mode-switch", type: "button", "data-focus": true,
      onclick: () => setMode(other),
    }, label),
  ]);
}

// The switch stores the choice; the first pick on a page load does not, so
// it follows the device until the user chooses.
function setMode(shell, mode) {
  if (shell.plays && mode === "manage") {
    renderPlaysOnly();
    return;
  }
  try {
    localStorage.setItem(MODE_KEY, mode);
  } catch {
    // Storage disabled: the choice lasts for this page.
  }
  show(shell, mode);
}

// In place of the Manage page a device that only plays asked for.
function renderPlaysOnly() {
  const node = document.getElementById("hint");
  clear(node).append(
    el("p", { role: "status", id: "plays-only" }, codeText("manage_only")),
    el("button", { type: "button", "data-focus": true, onclick: () => {
      dropPlaysOnly();
      focusPlay(document.getElementById("play"));
    } }, t("Dismiss")));
  node.hidden = false;
}

function dropPlaysOnly() {
  if (!document.getElementById("plays-only")) return;
  const node = document.getElementById("hint");
  node.hidden = true;
  clear(node);
}

// The note on an old config, until a person dismisses it (the host remembers
// it for every surface).
function renderHint() {
  const node = document.getElementById("hint");
  const dismiss = el("button", { type: "button", "data-focus": true,
    "data-action": "setup.hint_dismiss", onclick: async () => {
      try {
        await api.post("hint/dismiss");
      } catch {
        return;
      }
      node.hidden = true;
      clear(node);
    } }, t("Dismiss"));
  clear(node).append(
    el("p", {}, t("This version starts with its own settings and does not read those of the older version.")),
    el("a", { href: GUIDE, target: "_blank", rel: "noreferrer" }, t("Migration guide")),
    dismiss);
  node.hidden = false;
}

// Who the host says reads it and what it may do, and whether the old config
// note is due. A failed read says no to all; Play polls the state on its own.
async function loadState() {
  try {
    const state = await api.get("state");
    return { local: state.caller === "local", plays: state.right === "play", hint: state.hint === true };
  } catch {
    return { local: false, plays: false, hint: false };
  }
}

function show(shell, mode, page) {
  views += 1;
  const { hello } = shell;
  const switchTo = (next) => setMode(shell, next);
  document.body.dataset.mode = mode;
  renderBar(shell, mode, switchTo);
  const play = document.getElementById("play");
  const manage = document.getElementById("manage");
  play.hidden = mode !== "play";
  manage.hidden = mode !== "manage";
  clear(mode === "play" ? manage : play);
  const ctx = { hello, local: shell.local, mode, setMode: switchTo };
  if (mode === "play") renderPlay(play, ctx).then(() => focusPlay(play));
  else renderManage(manage, ctx, page);
}

// `#quit` is the tray's question about quitting: asked in a local session.
// Without a named page the first Manage view may jump to Setup.
function atBoot(shell, mode, asked) {
  if (asked === "quit") {
    if (shell.local && registry().quit) registry().quit();
  } else if (!asked && mode === "manage" && registry().first) {
    const manage = document.getElementById("manage");
    const start = views;
    registry().first((name) => {
      if (views !== start) return;
      show(shell, "manage", name);
      focus(manage.querySelector(`[data-page="${name}"]`));
    });
  }
}

// The Manage page the address names (`/#setup`, as `podstage open --page`
// and the tray open it), read once at load and then dropped from the
// address; null for none or an unknown name. `#session:<sandbox>` (a session
// line of the tray) also hands that sandbox to the Sessions page, which shows
// its tab once (LINKED_KEY in manage/session.mjs); the stored standard
// sandbox stays.
function askedPage() {
  const [name, sandbox] = location.hash.slice(1).split(":");
  if (!name) return null;
  history.replaceState(null, "", location.pathname + location.search);
  if (name === "session" && sandbox) {
    try {
      sessionStorage.setItem("podstage.manage.show", sandbox);
    } catch {
      // Storage disabled: the page shows its standard sandbox.
    }
  }
  return registry().manage.has(name) || name === "quit" ? name : null;
}

function bootFailed(text) {
  const root = document.getElementById("manage");
  root.hidden = false;
  clear(root).append(el("p", { class: "error", role: "alert" }, text));
}

async function boot() {
  bindKeys();
  bindGamepad();
  onMenu(() => focus(document.getElementById("mode-switch")));
  // A new address and a followed link are the person moving on, as a page
  // shown on their request is.
  window.addEventListener("hashchange", () => { views += 1; });
  document.addEventListener("click", (event) => {
    if (event.target.closest("a[href]")) views += 1;
  }, true);
  let hello;
  try {
    hello = await api.get("hello");
  } catch {
    await loadCatalog(browserLang());
    bootFailed(t("The host does not answer."));
    return;
  }
  await loadCatalog(pickLang(hello));
  const page = askedPage();
  const { local, plays, hint } = await loadState();
  if (hint) renderHint();
  if (plays && page) renderPlaysOnly();
  const shell = { hello, local, plays };
  const mode = plays ? "play" : page ? "manage" : pickMode();
  show(shell, mode, page === "quit" ? "session" : page);
  // A boot read that failed hid the local actions: a later state answer of a
  // page brings them. A right the host changed meanwhile applies at once.
  api.onState = (state) => {
    if (follow(shell, state.right === "play")) return;
    if (shell.local || state.caller !== "local") return;
    shell.local = true;
    show(shell, document.body.dataset.mode);
  };
  // Refused as a device that only plays: the state says so to the page.
  api.onManageOnly = () => {
    if (!shell.plays) api.get("state").catch(() => {});
  };
  atBoot(shell, mode, page);
}

// Applies the right of a state answer; true when the page was shown anew.
// Play keeps its screen: only the bar gains or loses the switch.
function follow(shell, plays) {
  if (shell.plays === plays) return false;
  shell.plays = plays;
  if (document.body.dataset.mode === "manage") {
    closeDialogs();
    show(shell, "play");
    renderPlaysOnly();
    return true;
  }
  if (!plays) dropPlaysOnly();
  renderBar(shell, "play", (next) => setMode(shell, next));
  return false;
}

boot().catch((err) => {
  report(err);
  bootFailed(String(err && err.message || err));
});
