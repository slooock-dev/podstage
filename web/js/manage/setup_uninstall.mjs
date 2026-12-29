// The "Remove podstage" card of Setup and its dialog. The dialog asks the
// inventory for exactly the options as set, again on each change, and offers
// a confirmation only while that answer stands: without it nothing may be
// removed. The confirmed sandboxes go along by id, so one added since stays.
//
// A local session runs the root part first (uninstall_run), since the
// hand-off's unit stops the service and with it pkexec; a root part that did
// not go through stops the uninstall. A device gets the root line to copy.
// While the run goes on the dialog cannot be left. After the hand-off the page
// asks the host nothing more and keeps the answer: a device's root line is
// its only copy.

import { api } from "../api.mjs";
import { el } from "../dom.mjs";
import { deliberate } from "../focus.mjs";
import { t, whyText } from "../i18n.mjs";
import { closeDialog, openDialog } from "./shell.mjs";
import { button, jobRefusal, refusal } from "./util.mjs";

// The groups of the inventory, by state.
function groupTitle(state) {
  switch (state) {
    case "removed": return t("Will be removed");
    case "kept": return t("Stays");
    default: return t("Not looked at");
  }
}

function itemLine(item) {
  return el("p", {}, el("span", {}, t(item.label)),
    item.detail ? el("span", { class: "mono muted m-wrap" }, ` ${item.detail}`) : null,
    item.why ? el("span", { class: "muted" }, ` ${whyText(item.why)}`) : null);
}

// The sandboxes the inventory lists as going: their ids from the rows'
// own list, never from the detail shown to a person.
function sandboxIds(items) {
  return items.filter((i) => i.key === "sandboxes" && i.state === "removed")
    .flatMap((i) => i.sandboxes).join(",");
}

// Plain http has no clipboard: the line stands selected instead.
export function commandBox(line) {
  const node = el("textarea", { class: "mono m-command", readonly: true, rows: "3", "data-focus": true,
    "aria-label": t("Root command"), onfocus: () => node.select() }, line);
  if (!navigator.clipboard) {
    node.setSelectionRange(0, line.length);
    return el("div", { class: "m-panel" }, node, el("p", { class: "muted" }, t("Copy the selected line.")));
  }
  return el("div", { class: "m-panel" }, node,
    button(t("Copy"), "", () => navigator.clipboard.writeText(line).catch(() => node.select()),
      { "data-action": "setup.copy_root_line" }));
}

// The nodes that report a handed-off uninstall, kept for reopening.
let handedOff = null;

export function uninstallCard(ctx) {
  const card = el("section", { class: "card m-card" }, el("h2", {}, t("Remove podstage")));
  const open = button(t("Uninstall …"), "danger", () => openUninstall(ctx),
    { "data-action": "setup.uninstall" });
  card.append(el("p", { class: "muted" }, t("Removes what this install put on the host.")),
    el("div", { class: "m-actions" }, open));
  return card;
}

// The dialog stays open during the run: the list and the outcome show in it.
function openUninstall(ctx) {
  const result = el("div", { class: "m-panel", role: "status" });
  const sandboxes = el("input", { type: "checkbox", "data-focus": true, checked: false,
    "data-action": "setup.uninstall_sandboxes", onchange: () => load() });
  const shared = el("input", { type: "checkbox", "data-focus": true,
    "data-action": "setup.uninstall_shared", onchange: () => load() });
  const list = el("div", { class: "m-panel" });
  const confirm = el("div", { class: "m-actions" });
  let layer = null;
  const close = button(t("Close"), "", () => closeDialog(layer), { "data-back": true });
  // The answer for the options as set; an older answer is never confirmed.
  let asked = 0;

  async function load() {
    asked += 1;
    const mine = asked;
    const req = { sandboxes: sandboxes.checked, shared: shared.checked };
    confirm.replaceChildren();
    list.replaceChildren(el("p", { class: "muted" }, t("checking …")));
    let items;
    try {
      items = (await api.get(`uninstall?sandboxes=${req.sandboxes}&shared=${req.shared}`)).items;
    } catch (err) {
      if (mine === asked) list.replaceChildren(el("p", { class: "error", role: "alert" }, refusal(err)));
      return;
    }
    if (mine !== asked) return;
    if (req.sandboxes) req.sandbox_ids = sandboxIds(items);
    list.replaceChildren(...["removed", "kept", "unread"].map((state) => {
      const rows = items.filter((i) => i.present && i.state === state);
      return rows.length ? el("div", { class: "m-panel" }, el("h3", {}, groupTitle(state)), rows.map(itemLine)) : null;
    }).filter(Boolean));
    confirm.replaceChildren(deliberate(el("button", { type: "button", class: "danger", "data-focus": true,
      "data-key": "uninstall-yes",
      ...(ctx.local ? { "data-action": "setup.uninstall_root_run" } : { "data-action": "setup.uninstall" }),
      onclick: () => run(req) }, t("Uninstall"))));
  }

  async function run(req) {
    // A second click of the same press.
    if (close.disabled) return;
    confirm.replaceChildren();
    for (const control of [sandboxes, shared, close]) control.disabled = true;
    const say = (text, ...more) => result.replaceChildren(el("p", {}, text), ...more.filter(Boolean));
    try {
      if (ctx.local) {
        say(t("Removing the system rules …"));
        const job = await api.job((await api.post("uninstall/run", req)).job, (j) => {
          if (j.progress && j.progress.text) say(t("Removing the system rules …"), el("p", {}, j.progress.text));
        });
        if (job.state !== "done" && job.code !== "nothing_to_fix") {
          say(t("Nothing was removed: {msg}", { msg: jobRefusal(job) }),
            el("p", { class: "muted" }, t("Finish with the CLI: podstage uninstall")));
          return;
        }
        if (job.state === "done" && !job.result.ok) {
          say(t("Nothing was removed: the root step failed."), el("p", { class: "mono m-wrap" }, job.result.output));
          return;
        }
      }
      const off = await api.post("uninstall", req);
      api.keepPage();
      say(t("podstage is removed in {n} s. The report is in the journal of {unit}.",
        { n: off.delay_s, unit: off.unit }),
      el("p", { class: "mono" }, `journalctl --user -u ${off.unit}`),
      !ctx.local && off.root_shell
        ? el("div", { class: "m-panel" }, el("p", {}, t("Run this on the host as well:")), commandBox(off.root_shell))
        : null);
      handedOff = Array.from(result.childNodes);
    } catch (err) {
      say(refusal(err));
    } finally {
      close.disabled = false;
    }
  }

  layer = openDialog([
    el("h2", {}, t("Remove podstage")),
    el("label", { class: "m-check" }, sandboxes, t("Also delete sandboxes (Steam logins, saves)")),
    el("label", { class: "m-check" }, shared, t("Also remove shared pieces")),
    list,
    result,
    confirm,
    el("div", { class: "m-actions" }, close)]);
  layer.node.querySelector(".m-dialog-box").classList.add("m-dialog-wide");
  if (handedOff) {
    for (const box of [sandboxes, shared]) box.disabled = true;
    result.replaceChildren(...handedOff);
  } else {
    load();
  }
}
