// Entry module of the signed-in page: loads hello and the catalog, picks the
// mode and renders it. Play is the sofa view (large text, gamepad); Manage
// mirrors the desktop window. Each mode has its root in index.html; the bar
// above both holds the switch between them.
//
// Pages register themselves: registerPlay(fn) and registerManage(name, fn),
// fn(root, ctx) rendering into root. ctx: {hello, mode, setMode}; Manage
// pages also get {page, pages, show(name)}.

import { api } from "./api.mjs";
import { clear, el } from "./dom.mjs";
import { bindKeys, focus, focusFirst } from "./focus.mjs";
import { bindGamepad, connected, onMenu } from "./gamepad.mjs";
import { browserLang, loadCatalog, pickLang, t } from "./i18n.mjs";
// Register themselves through registerPlay and registerManage below.
import "./play.mjs";
import "./manage/shell.mjs";

const MODE_KEY = "podstage.mode";
const MODES = ["play", "manage"];

// Kept on a function declaration: those exist before any module body runs,
// so a page module that imports this one and is itself imported from here
// can register at its top level. A top-level const would not exist yet
// (temporal dead zone) and the page would throw on import.
function registry() {
  if (!registry.store) registry.store = { play: null, manage: new Map() };
  return registry.store;
}

export function registerPlay(fn) {
  registry().play = fn;
}

export function registerManage(name, fn) {
  registry().manage.set(name, fn);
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

function renderBar(hello, mode, setMode) {
  const other = mode === "play" ? "manage" : "play";
  const label = other === "play" ? t("Back to Play") : t("Manage");
  clear(document.getElementById("bar")).append(
    el("span", { class: "brand" }, "podstage"),
    hello && hello.host ? el("span", { class: "host" }, hello.host) : null,
    el("button", {
      id: "mode-switch", type: "button", "data-focus": true,
      onclick: () => setMode(other),
    }, label),
  );
}

// The switch stores the choice; the first pick on a page load does not, so
// it follows the device until the user chooses.
function setMode(hello, mode) {
  try {
    localStorage.setItem(MODE_KEY, mode);
  } catch {
    // Storage disabled: the choice lasts for this page.
  }
  show(hello, mode);
}

function show(hello, mode) {
  const switchTo = (next) => setMode(hello, next);
  document.body.dataset.mode = mode;
  renderBar(hello, mode, switchTo);
  const play = document.getElementById("play");
  const manage = document.getElementById("manage");
  play.hidden = mode !== "play";
  manage.hidden = mode !== "manage";
  clear(mode === "play" ? manage : play);
  const ctx = { hello, mode, setMode: switchTo };
  if (mode === "play") renderPlay(play, ctx).then(() => focusPlay(play));
  else renderManage(manage, ctx);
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
  let hello;
  try {
    hello = await api.get("hello");
  } catch {
    await loadCatalog(browserLang());
    bootFailed(t("The host does not answer."));
    return;
  }
  await loadCatalog(pickLang(hello));
  show(hello, pickMode());
}

boot().catch((err) => bootFailed(String(err && err.message || err)));
