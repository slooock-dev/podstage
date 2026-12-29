// Play's modal layers (sofa sized): the overlay stack, the question of a
// blocked sign-in and the "New sandbox" dialog.

import { api } from "./api.mjs";
import { append, clear, el } from "./dom.mjs";
import { deliberate, focus, focusFirst, focusables } from "./focus.mjs";
import { t } from "./i18n.mjs";
import { refusal } from "./manage/util.mjs";

const layers = [];
// Restores the page's focus once the last layer closed and its opener left.
let fallback = null;

export function setFallback(fn) {
  fallback = fn;
}

export function overlayOpen() {
  return layers.length > 0;
}

function setInert() {
  const top = layers[layers.length - 1] || null;
  for (const id of ["bar", "hint", "play", "manage"]) {
    const node = document.getElementById(id);
    if (node) node.inert = Boolean(top);
  }
  for (const o of layers) o.node.inert = o !== top;
}

// Shows content as a modal layer above the page and everything opened
// before. Returns the layer; close(layer) removes it.
export function openOverlay(content, cls) {
  const node = el("div", { class: `overlay ${cls || ""}`, role: "dialog", "aria-modal": "true" },
    el("div", { class: "overlay-box card" }, content));
  const layer = { node, before: document.activeElement, cleanup: [] };
  layers.push(layer);
  document.body.append(node);
  setInert();
  focusFirst(node);
  return layer;
}

export function closeOverlay(layer) {
  const i = layers.indexOf(layer);
  if (i < 0) return;
  layers.splice(i, 1);
  for (const fn of layer.cleanup) fn();
  layer.node.remove();
  setInert();
  const top = layers[layers.length - 1];
  if (top) {
    focusFirst(top.node);
  } else if (layer.before && layer.before.isConnected && focusables().includes(layer.before)) {
    focus(layer.before);
  } else if (fallback) {
    fallback();
  }
}

export function setContent(layer, content) {
  // dom.append flattens nested arrays; Element.append would print them.
  append(clear(layer.node.firstChild), content);
  focusFirst(layer.node);
}

// The question of a blocked sign-in, sofa sized (the shape of shell.ask).
export function question(title, lines, choices) {
  return new Promise((resolve) => {
    let layer = null;
    const done = (value) => {
      closeOverlay(layer);
      resolve(value);
    };
    const cancel = el("button", { type: "button", "data-focus": true, "data-back": true,
      onclick: () => done(null) }, t("Cancel"));
    layer = openOverlay([
      el("h2", {}, title),
      lines.map((line) => el("p", {}, line)),
      el("div", { class: "actions" },
        choices.map(([text, value, primary, attrs]) => deliberate(el("button", {
          type: "button", class: primary ? "primary" : null, "data-focus": true,
          onclick: () => done(value), ...attrs,
        }, text))),
        cancel),
    ]);
    focus(cancel);
  });
}

// created(name) runs once the host made it; failed(err) is true for an
// error the page handles itself (the host does not answer).
export function openNewSandbox(created, failed) {
  const input = el("input", { type: "text", name: "name", autocomplete: "off",
    spellcheck: "false", maxlength: "64", "data-focus": true, required: true });
  const error = el("p", { class: "error", role: "alert" });
  let layer = null;
  const done = (name) => setContent(layer, [
    el("h2", {}, t("New sandbox")),
    el("p", {}, t("Sandbox {name} created.", { name })),
    el("div", { class: "actions" },
      el("button", { type: "button", class: "primary", "data-focus": true, "data-back": true,
        onclick: () => closeOverlay(layer) }, t("Done"))),
  ]);
  const form = el("form", { class: "new-sandbox", onsubmit: async (event) => {
    event.preventDefault();
    const name = input.value.trim();
    error.textContent = "";
    try {
      await api.post("sandboxes", { name });
    } catch (err) {
      if (failed(err)) return;
      error.textContent = (err.fields && err.fields.name) || refusal(err);
      return;
    }
    done(name);
    created(name);
  } },
  el("label", {}, t("Name"), input),
  error,
  el("div", { class: "actions" },
    el("button", { type: "submit", class: "primary", "data-focus": true,
      "data-action": "sandboxes.add" }, t("Create")),
    el("button", { type: "button", "data-focus": true, "data-back": true,
      onclick: () => closeOverlay(layer) }, t("Cancel"))));
  layer = openOverlay([el("h2", {}, t("New sandbox")), form]);
  focus(input);
}
