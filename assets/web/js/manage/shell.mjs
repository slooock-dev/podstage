// Manage mode's frame: the sidebar with the desktop window's pages plus
// Devices and the version label; the switch to Play is the bar's. A page
// renders into the content column through registerPage. Also what every
// Manage page shares: the dialog and the poll loop.
//
// This module loads every page module; tests/test_web_parity.py fails for
// a page under manage/ that is not imported here. A page registers while
// it is imported, before this module's body runs, so it may use only the
// function declarations below at its top level. The sidebar order is
// ORDER; the default page is the first one registered, so session.mjs is
// imported first.

import { registerManage } from "../app.mjs";
import { append, clear, el } from "../dom.mjs";
import { deliberate, focus, focusFirst, focusables } from "../focus.mjs";
import { t } from "../i18n.mjs";
import "./session.mjs";
import "./sandboxes.mjs";
import "./games.mjs";
import "./setup.mjs";
import "./logs.mjs";
import "./devices.mjs";

const ORDER = ["session", "sandboxes", "games", "setup", "logs", "devices"];

function label(name) {
  switch (name) {
    case "session": return t("Session");
    case "sandboxes": return t("Sandboxes");
    case "games": return t("Games");
    case "setup": return t("Setup");
    case "logs": return t("Logs");
    case "devices": return t("Devices");
    default: return name;
  }
}

// Builds sidebar and content column into root and returns the column.
// The shell cleared root before this runs, so a nav button that was
// pressed has left the document with the focus: with the focus nowhere,
// the shown page's nav button takes it, else an arrow would start from
// the first control of the whole document.
function frame(root, ctx) {
  const nav = el("nav", { class: "m-nav", "aria-label": t("Manage") }, ORDER.map((name) =>
    el("button", {
      type: "button", "data-focus": true, "data-page": name,
      "aria-current": name === ctx.page ? "page" : null,
      onclick: () => { if (name !== ctx.page) ctx.show(name); },
    }, label(name))));
  const side = el("aside", { class: "m-side" },
    nav,
    el("p", { class: "m-foot muted mono" }, ctx.hello && ctx.hello.version ? `v${ctx.hello.version}` : ""));
  const content = el("section", { class: "m-content" });
  root.classList.add("m-root");
  append(clear(root), [side, content]);
  const active = document.activeElement;
  if (!active || active === document.body) focus(nav.querySelector(`[data-page="${ctx.page}"]`));
  return content;
}

// render(content, ctx) draws the page into its column; ctx as app.mjs
// passes it. The column leaves the document when another page or mode is
// shown: a page's timers end on content.isConnected.
export function registerPage(name, render) {
  registerManage(name, (root, ctx) => render(frame(root, ctx), ctx));
}

// -- poll loop -------------------------------------------------------------------

// Runs fn now and then every ms while node is in the document; skipped
// while the page is hidden. A failing fn does not end the loop.
export function every(node, ms, fn) {
  const tick = async () => {
    if (!node.isConnected) return;
    if (document.visibilityState === "visible") {
      try {
        await fn();
      } catch {
        // fn reports its own errors; the next tick tries again.
      }
    }
    if (node.isConnected) setTimeout(tick, ms);
  };
  return tick();
}

// -- dialog --------------------------------------------------------------------

const layers = [];

function setInert() {
  const top = layers[layers.length - 1] || null;
  for (const id of ["bar", "play", "manage"]) {
    const node = document.getElementById(id);
    if (node) node.inert = Boolean(top);
  }
  for (const layer of layers) layer.node.inert = layer !== top;
}

// Shows content as a modal layer; the page behind is inert, so arrows and
// Tab stay in it. Returns the layer for closeDialog; layer.cleanup runs on
// close.
export function openDialog(content) {
  const node = el("div", { class: "m-dialog", role: "dialog", "aria-modal": "true" },
    el("div", { class: "m-dialog-box card" }, content));
  const layer = { node, before: document.activeElement, cleanup: [] };
  layers.push(layer);
  document.body.append(node);
  setInert();
  focusFirst(node);
  return layer;
}

export function closeDialog(layer) {
  const i = layers.indexOf(layer);
  if (i < 0) return;
  layers.splice(i, 1);
  for (const fn of layer.cleanup) fn();
  layer.node.remove();
  setInert();
  const top = layers[layers.length - 1];
  if (top) focusFirst(top.node);
  else if (layer.before && layer.before.isConnected && focusables().includes(layer.before)) focus(layer.before);
}

// A question with one button per choice ([label, value, primary]) and
// Cancel. Resolves with the chosen value, null on Cancel or Escape. The
// questions delete, close Steam or uninstall: the dialog starts on Cancel
// and a choice takes no activation left over from the press that opened
// it (focus.deliberate).
export function ask(title, lines, choices) {
  return new Promise((resolve) => {
    let layer = null;
    const done = (value) => {
      closeDialog(layer);
      resolve(value);
    };
    const cancel = el("button", { type: "button", "data-focus": true, "data-back": true,
      onclick: () => done(null) }, t("Cancel"));
    layer = openDialog([
      el("h2", {}, title),
      lines.map((line) => el("p", {}, line)),
      el("div", { class: "m-actions" },
        choices.map(([text, value, primary]) => deliberate(el("button", {
          type: "button", class: primary ? "primary" : null, "data-focus": true,
          onclick: () => done(value),
        }, text))),
        cancel),
    ]);
    focus(cancel);
  });
}
