// What a device that is let in gets, chosen in the same step (Devices: the
// allow, the code, the PIN of a Moonlight): the right, which the host alone
// offers, and for a device that plays its sandboxes. Several are never all
// unsaid: with one it is ticked, with more none is, and the caller's button
// waits for a tick. A new sandbox is made with the defaults of "New sandbox"
// before the device is let in: when that fails nobody gets in, and a second
// try does not make it again. The same list edits a device that is in.

import { api } from "../api.mjs";
import { el } from "../dom.mjs";
import { t } from "../i18n.mjs";
import { refusal, textInput } from "./util.mjs";

// Mirrors the contract limit sandbox_name_max (a test holds the two equal).
const NAME_MAX = 64;

// A sandbox name after a device's by the host's rule: ASCII letters, digits
// and dashes, numbered while `taken` holds it. Empty when nothing is left.
export function nameAfter(device, taken) {
  const base = device.normalize("NFKD").replace(/\p{M}/gu, "").toLowerCase()
    .replace(/[^a-z0-9]+/g, "-").replace(/^-+|-+$/g, "");
  if (!base) return "";
  let name = base;
  for (let n = 2; taken.includes(name); n += 1) name = `${base}-${n}`;
  return name;
}

// What a device may do, in one line.
export function mayText(right) {
  return right === "manage" ? t("May play and manage") : t("May play");
}

// The two rights to pick from, each with its short line; changed(right) runs
// with each pick. name tells two of them on a page apart.
export function rightPick(name, right, changed) {
  const option = (value, label, line) => {
    const box = el("input", { type: "radio", name, value, "data-focus": true, "data-key": `${name}-${value}`,
      checked: value === right, onchange: () => changed(value) });
    return el("label", { class: "m-check m-right" }, box,
      el("span", {}, label, el("span", { class: "muted m-right-line" }, line)));
  };
  return el("div", { class: "m-rights", role: "radiogroup", "aria-label": t("Rights") },
    option("play", t("Play"), t("Starts and streams the sandboxes it may open.")),
    option("manage", t("Play and manage"), t("Also changes settings, games, sandboxes and devices.")));
}

// The sandboxes to tick. names: those of the host. devices: named beside the
// sandboxes their own list holds. device: the name a new sandbox is
// suggested after. opens: what is ticked at first, null for all; without it
// the only sandbox. changed() runs with every change.
export function sandboxList({ names, devices, device, opens, changed }) {
  const own = [...names];
  const first = opens === undefined ? own.filter(() => own.length === 1) : opens || [];
  const list = el("div", { class: "m-opens-list" });
  const boxes = [];
  const all = el("input", { type: "checkbox", name: "all", "data-focus": true, checked: opens === null });
  const fresh = el("input", { type: "checkbox", name: "new", "data-focus": true });
  const name = textInput(nameAfter(device || "", own), { maxlength: String(NAME_MAX), name: "new-name",
    "aria-label": t("Name of the new sandbox"), placeholder: t("Name of the new sandbox") });
  const add = (sandbox, checked) => {
    const box = el("input", { type: "checkbox", value: sandbox, "data-focus": true, checked });
    box.addEventListener("change", sync);
    boxes.push(box);
    const also = devices.filter((d) => d.sandboxes && d.sandboxes.includes(sandbox)).map((d) => d.name);
    list.append(el("label", { class: "m-check" }, box, el("span", {}, sandbox,
      also.length ? el("span", { class: "muted m-also" }, t("also: {devices}", { devices: also.join(", ") })) : null)));
  };
  function sync() {
    for (const box of [...boxes, fresh]) box.disabled = all.checked;
    name.hidden = !fresh.checked || all.checked;
    changed();
  }
  for (const sandbox of own) add(sandbox, first.includes(sandbox));
  const ticked = () => boxes.filter((b) => b.checked).map((b) => b.value);
  const makes = () => fresh.checked && !all.checked;
  all.addEventListener("change", sync);
  fresh.addEventListener("change", () => {
    sync();
    if (makes()) name.focus();
  });
  let typed = false;
  name.addEventListener("input", () => {
    typed = true;
    changed();
  });
  name.hidden = true;
  for (const box of [...boxes, fresh]) box.disabled = all.checked;
  return {
    node: el("div", { class: "m-opens", role: "group", "aria-label": t("Sandboxes") },
      el("p", { class: "m-caption" }, t("Sandboxes")),
      list,
      el("div", { class: "m-opens-list" },
        el("label", { class: "m-check" }, fresh, t("New sandbox for this device")),
        el("label", { class: "m-check" }, all, t("All, also new ones"))),
      name),
    // Something is chosen, and a new sandbox has a name.
    ready: () => all.checked || (makes() ? name.value.trim() !== "" : ticked().length > 0),
    // The suggestion follows the device until somebody typed a name.
    suggest: (to) => {
      if (!typed) name.value = nameAfter(to, own);
    },
    // The contract's list, null for all. Makes the new sandbox first.
    settle: async () => {
      if (all.checked) return null;
      if (makes()) {
        const made = name.value.trim();
        await api.post("sandboxes", { name: made });
        own.push(made);
        add(made, true);
        fresh.checked = false;
        typed = false;
        name.value = nameAfter(device || "", own);
        sync();
      }
      return ticked();
    },
  };
}

export const chooseText = () => t("Choose what this device may open.");

// Both picks of a device to let in. right: whether its caller offers one.
// key: tells the radios of two dialogs apart. grant() is the body's part.
export function accessPick({ key, right, changed, ...listed }) {
  let picked = "play";
  const list = sandboxList({ ...listed, changed });
  const hint = el("p", { class: "muted" }, chooseText());
  const node = el("div", { class: "m-form" },
    right ? rightPick(key, picked, (to) => {
      picked = to;
      list.node.hidden = picked === "manage";
      changed();
    }) : null,
    list.node, hint);
  const ready = () => picked === "manage" || list.ready();
  return {
    node,
    // Read by the caller at each change; the line keeps its room.
    ready: () => {
      const yes = ready();
      hint.classList.toggle("m-unshown", yes);
      return yes;
    },
    grant: async () => (picked === "manage" ? { right: "manage" }
      : { right: "play", sandboxes: await list.settle() }),
  };
}

// Why letting a device in failed: the field that is wrong, or the code.
export function accessRefusal(err) {
  const fields = (err && err.code === "invalid" && err.fields) || {};
  return fields.name || fields.sandboxes || refusal(err);
}
