// Modal layer stacks: Manage's dialogs and Play's sofa sized overlays, each
// a stack of its own with its own classes. A layer shows content above the
// page and everything opened before; the page behind and the layers below
// are inert, so arrows and Tab stay in the top layer.

import { el } from "./dom.mjs";
import { deliberate, focus, focusFirst, focusables } from "./focus.mjs";
import { t } from "./i18n.mjs";

// dialog: the layer's class, box: its content box's, actions: the button
// row's of ask. fallback() restores the page's focus once the last layer
// closed and its opener left.
export function layerStack({ dialog, box, actions, fallback }) {
  const layers = [];

  function setInert() {
    const top = layers[layers.length - 1] || null;
    for (const id of ["bar", "hint", "play", "manage"]) {
      const node = document.getElementById(id);
      if (node) node.inert = Boolean(top);
    }
    for (const layer of layers) layer.node.inert = layer !== top;
  }

  // Shows content as a modal layer, cls added to its class. Returns the
  // layer for close; layer.cleanup runs on close.
  function open(content, cls) {
    const node = el("div", { class: cls ? `${dialog} ${cls}` : dialog, role: "dialog", "aria-modal": "true" },
      el("div", { class: box }, content));
    const layer = { node, before: document.activeElement, cleanup: [] };
    layers.push(layer);
    document.body.append(node);
    setInert();
    focusFirst(node);
    return layer;
  }

  function close(layer) {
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

  // A question with one button per choice ([label, value, primary, attrs])
  // and Cancel. Resolves with the chosen value, null on Cancel or Escape.
  // The questions delete, close Steam or uninstall: the layer starts on
  // Cancel, or on a harmless choice with data-start among its attrs, and a
  // choice takes no activation left over from the press that opened it
  // (focus.deliberate).
  function ask(title, lines, choices) {
    return new Promise((resolve) => {
      let layer = null;
      const done = (value) => {
        close(layer);
        resolve(value);
      };
      const cancel = el("button", { type: "button", "data-focus": true, "data-back": true,
        onclick: () => done(null) }, t("Cancel"));
      layer = open([
        el("h2", {}, title),
        lines.map((line) => el("p", {}, line)),
        el("div", { class: actions },
          choices.map(([text, value, primary, attrs]) => deliberate(el("button", {
            type: "button", class: primary ? "primary" : null, "data-focus": true,
            onclick: () => done(value), ...attrs,
          }, text))),
          cancel),
      ]);
      focus(layer.node.querySelector("[data-start]") || cancel);
    });
  }

  // Closes every layer, for a page that goes away. A question is left
  // unanswered: nothing it was about to do happens.
  function closeAll() {
    while (layers.length) close(layers[layers.length - 1]);
  }

  return { open, close, closeAll, ask, isOpen: () => layers.length > 0 };
}
