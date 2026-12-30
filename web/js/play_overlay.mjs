// Play's modal layers (sofa sized): the overlay stack, the question of a
// blocked sign-in and the "New sandbox" dialog.

import { api } from "./api.mjs";
import { append, clear, el } from "./dom.mjs";
import { focus, focusFirst } from "./focus.mjs";
import { t } from "./i18n.mjs";
import { layerStack } from "./layers.mjs";
import { refusal } from "./manage/util.mjs";

// Restores the page's focus once the last layer closed and its opener left.
let fallback = null;
// Play's own layer stack (layers.mjs); Manage's dialogs are another.
const overlays = layerStack({
  dialog: "overlay",
  box: "overlay-box card",
  actions: "actions",
  fallback: () => {
    if (fallback) fallback();
  },
});

export function setFallback(fn) {
  fallback = fn;
}

export function overlayOpen() {
  return overlays.isOpen();
}

export function openOverlay(content, cls) {
  return overlays.open(content, cls);
}

export function closeOverlay(layer) {
  overlays.close(layer);
}

export function setContent(layer, content) {
  // dom.append flattens nested arrays; Element.append would print them.
  append(clear(layer.node.firstChild), content);
  focusFirst(layer.node);
}

// The question of a blocked sign-in, sofa sized.
export function question(title, lines, choices) {
  return overlays.ask(title, lines, choices);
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
