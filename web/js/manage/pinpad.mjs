// The PIN pad of "Pair Moonlight device": the waiting request first, then
// its digits by touch, mouse or keys. The PIN goes with that request alone,
// so nothing is chosen for the user: a request of another device may be the
// only one waiting (it gets the focus, not the selection). The list is asked
// every POLL_MS while the pad is open; a line says why it is empty.

import { api } from "../api.mjs";
import { el } from "../dom.mjs";
import { focus } from "../focus.mjs";
import { t } from "../i18n.mjs";
import { closeDialog, openDialog } from "./shell.mjs";
import { button, refusal } from "./util.mjs";

const POLL_MS = 2000;

function sleep(ms) {
  return new Promise((resolve) => setTimeout(resolve, ms));
}

// The address and the name of a waiting request, each in its own element:
// the name is the client's choice and may look like an address.
export function deviceLines(p) {
  return [
    el("span", { class: "m-pair-address mono" }, `${t("Address")}: ${p.address}`),
    el("span", { class: "m-pair-name" }, `${t("Name")}: `,
      el("bdi", {}, p.name ? `"${p.name}"` : t("Unnamed device"))),
  ];
}

// What a refusal of the head says; a head of another version has its own
// line, the API's detail is English.
function refused(err) {
  return err.code === "image_missing"
    ? t("The stream host has another version. Rebuild the image on the Setup page.") : refusal(err);
}

// host: the name Moonlight lists. paired(device) runs after a pairing.
// chosen: the waiting request the pad opens for, or null.
export function openPinPad(host, paired, chosen) {
  let selected = chosen || null;
  let waiting = [];
  let listed = "";
  // Whether the host answered the list, and what it refused it with.
  let answered = false;
  let pollError = "";
  let digits = "";
  let busy = false;
  // Closing the pad drops the answer of a pairing still waiting on the host.
  const abort = new AbortController();
  const cells = [0, 1, 2, 3].map(() => el("span", { class: "m-pin-cell mono" }));
  const status = el("p", { class: "m-pin-status", role: "status" });
  const target = el("div", { class: "m-pin-target" });
  const note = el("p", { class: "m-pin-note muted", role: "status" });
  // The request the target shows.
  let shown = null;
  const list = el("div", { class: "m-actions" });
  const keys = [];
  let layer = null;
  const close = button(t("Close"), "", () => closeDialog(layer), { "data-back": true });

  const show = () => {
    cells.forEach((cell, i) => { cell.textContent = digits[i] || ""; });
    for (const k of keys) k.disabled = busy || !selected;
    for (const b of list.children) {
      b.disabled = busy;
      b.setAttribute("aria-pressed", String(Boolean(selected) && b.dataset.request === selected.request));
    }
    if (selected !== shown) {
      shown = selected;
      target.replaceChildren(...(selected ? [...deviceLines(selected),
        el("p", { class: "m-state" }, t("Enter the PIN this device shows. Check that this is its address."))] : []));
    }
    let why = "";
    if (pollError) why = pollError;
    else if (answered && !waiting.length) why = t("Start pairing in Moonlight on the device first.");
    else if (answered && !selected) why = t("Choose your device. Check its address.");
    if (note.textContent !== why) note.textContent = why;
  };
  const choose = (p) => {
    selected = p;
    digits = "";
    status.textContent = "";
    show();
    focus(keys[0]);
  };
  // The buttons are rebuilt only when the list changed, so focus stays.
  const offer = () => {
    const sig = JSON.stringify(waiting);
    if (sig === listed) return;
    listed = sig;
    const active = document.activeElement;
    const key = list.contains(active) ? active.dataset.key : null;
    const inPad = keys.includes(active);
    list.replaceChildren(...waiting.map((p) => button(deviceLines(p), "m-pin-request", () => choose(p),
      { "data-key": `pin-request-${p.request}`, "data-request": p.request })));
    const gone = selected && !waiting.some((p) => p.request === selected.request);
    if (gone) {
      selected = null;
      digits = "";
      status.textContent = t("This pairing request is gone. Ask the device to pair again.");
    }
    show();
    const again = [...list.children].find((b) => b.dataset.key === key);
    if (again) focus(again);
    else if (key || (gone && inPad)) focus(list.children[0] || close);
    else if (!selected && waiting.length === 1 && (active === close || active === document.body)) {
      focus(list.children[0]);
    }
  };
  async function poll() {
    while (!abort.signal.aborted) {
      try {
        const res = await api.get("auth/devices/pending");
        if (abort.signal.aborted) return;
        pollError = "";
        answered = true;
        // While a PIN is out its request has left the list: no news.
        if (!busy) {
          waiting = res.pending;
          offer();
        }
      } catch (err) {
        pollError = refused(err);
      }
      show();
      await sleep(POLL_MS);
    }
  }

  const press = (d) => {
    if (busy || !selected || digits.length >= 4) return;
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
    try {
      const device = await api.post("auth/devices/pair", { request: selected.request, pin: digits },
        { signal: abort.signal });
      closeDialog(layer);
      paired(device);
      return;
    } catch (err) {
      if (err.name === "AbortError") return;
      status.textContent = err.code === "invalid" ? t("Enter the four digits Moonlight shows.")
        : refused(err);
      // The head ended that request: it takes no second PIN.
      if (err.code === "no_pending" || err.code === "pair_failed") selected = null;
    }
    busy = false;
    digits = "";
    show();
    if (!selected) focus(close);
  }

  const key = (label, id, onclick, cls) => {
    const b = button(label, `m-pin-key ${cls || ""}`.trim(), onclick, { "data-key": `pin-${id}` });
    keys.push(b);
    return b;
  };
  const pad = el("div", { class: "m-pin-pad" },
    ["1", "2", "3", "4", "5", "6", "7", "8", "9"].map((d) => key(d, d, () => press(d))),
    key(t("Clear"), "clear", () => { if (!busy) { digits = ""; show(); } }, "m-pin-wide"),
    key("0", "0", () => press("0")),
    key(t("Delete"), "delete", erase, "m-pin-wide"));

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

  layer = openDialog([
    el("h2", {}, t("Pair Moonlight device")),
    el("p", {}, t("Select {name} in Moonlight. Then choose your device here and check its address.", { name: host })),
    note,
    list,
    target,
    el("div", { class: "m-pin-cells" }, cells),
    pad,
    status,
    el("div", { class: "m-actions" }, close),
  ]);
  layer.cleanup.push(() => {
    abort.abort();
    document.removeEventListener("keydown", onKey);
  });
  show();
  focus(selected ? keys[0] : close);
  poll();
}
