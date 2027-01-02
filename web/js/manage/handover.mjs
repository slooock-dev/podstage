// Taking over the signed-in devices of another podstage (Devices), both ends:
// the question of the other podstage here, and the way of its devices to
// here: a button per podstage that one search found when the page opened, the
// wait with the number both ends show, the list to pick from, and the line
// with the devices that have yet to sign in. Without another podstage the
// page has nothing of it.
//
// The names of hosts and devices come from the other podstage: they reach the
// page as text nodes only. The search finds whatever announces itself, under
// any name, and a stranger's podstage allows its own request: the address
// stands beside the name, the list says when to go on, and nobody in it
// manages here without a tick. The part stands below the cards: the search
// ends seconds after the page drew, and above them it would move Allow or
// Remove under the pointer.

import { api } from "../api.mjs";
import { append, clear, el } from "../dom.mjs";
import { focusFirst } from "../focus.mjs";
import { t } from "../i18n.mjs";
import { accessRefusal, mayText, sandboxList } from "./access.mjs";
import { ask, closeDialog, every, openDialog } from "./shell.mjs";
import { button, enc, refusal } from "./util.mjs";

// While the other host's answer is awaited; each read asks there once.
const POLL_MS = 2000;

const REFUSALS = {
  host_too_old: (name) => t("podstage on {name} is too old for this.", { name }),
  no_answer: (name) => t("{name} does not answer.", { name }),
  requests_off: (name) => t("{name} takes no access requests. Its Setup page switches them on.", { name }),
  request_pending: (name) => t("Another device waits for an answer on {name}. Try again in a few minutes.", { name }),
  too_many: () => t("Wait a few minutes, then ask again."),
  busy: () => t("Another takeover of devices is running."),
  not_found: (name) => t("The list of {name} is gone. Ask again.", { name }),
  invites_used: (name) => t("{name} did not confirm it, but an invite of this takeover is used already. Check the devices on this page, then ask again for the missing ones.", { name }),
};
// Refusals of a take after which the list takes no second try.
const OVER = ["not_found", "invites_used"];

function said(err, name) {
  const words = err && REFUSALS[err.code];
  return words ? words(name) : accessRefusal(err);
}

// -- the question of another podstage ---------------------------------------------

function askedLines(r) {
  return [
    t("podstage on '{name}' at {address} asks for the devices of this PC.", { name: r.name, address: r.address }),
    t("It gets their names and what each may do. Then they sign in there by themselves; what they may do there is chosen there."),
    t("Allow only if '{name}' shows {check}.", { name: r.name, check: r.check }),
  ];
}

// The card of another podstage that asks. Only the PC itself allows it, which
// sends every device to another host; a device that manages may deny it.
// answered(text, error) goes on.
export function askedCard(r, { local, answered }) {
  const [asks, gets, compare] = askedLines(r);
  const send = async (post, text) => {
    try {
      await post();
    } catch (err) {
      answered(err && err.status === 404 ? t("The request expired or was answered elsewhere.") : refusal(err), true);
      return;
    }
    answered(text, false);
  };
  const allow = async () => {
    const yes = await ask(t("Hand the devices over to '{name}'?", { name: r.name }), [gets, compare],
      [[t("Allow"), true, true, { "data-action": "devices.allow", "data-key": "hand-over-yes" }]]);
    if (!yes) return;
    await send(() => api.post(`auth/requests/${enc(r.id)}/allow`, { handover: true }),
      t("Devices handed over to '{name}'.", { name: r.name }));
  };
  const deny = () => send(() => api.post(`auth/requests/${enc(r.id)}/deny`),
    t("'{name}' denied.", { name: r.name }));
  return el("section", { class: "card m-card" },
    el("h2", { class: "m-sb-name" }, r.name),
    el("div", { class: "m-lines" }, el("p", {}, asks), el("p", {}, gets), el("p", { class: "m-state" }, compare)),
    local ? null : el("p", { class: "muted" }, t("Only the PC itself can allow this: its own podstage page or its tray.")),
    el("div", { class: "m-actions" },
      local && button(t("Allow …"), "primary", allow, { "data-action": "devices.allow", "data-key": `allow-${r.id}` }),
      button(t("Deny"), "", deny, { "data-action": "devices.deny", "data-key": `deny-${r.id}` })));
}

// -- taking devices over ----------------------------------------------------------

const running = (flow) => flow.state === "waiting" || flow.state === "listed";

// One device of the list of the podstage `host`: ticked, with its sandboxes
// here. One that manages there has a second tick, off at first, to manage here
// too; then it opens every sandbox.
function pickRow(d, host, names, devices, changed) {
  const box = el("input", { type: "checkbox", name: "take", value: d.id, checked: true, "data-focus": true });
  const list = sandboxList({ names, devices, device: d.name, changed: () => {} });
  const there = d.right === "manage";
  const manage = el("input", { type: "checkbox", name: "manage", value: d.id, "data-focus": true });
  const more = there ? el("label", { class: "m-check" }, manage, t("May manage this PC too")) : null;
  const sync = () => {
    if (more) more.hidden = !box.checked;
    list.node.hidden = !box.checked || manage.checked;
    changed();
  };
  box.addEventListener("change", sync);
  manage.addEventListener("change", sync);
  return {
    node: el("div", { class: "m-sub-card m-take" },
      el("label", { class: "m-check m-right" }, box,
        el("span", {}, d.name, el("span", { class: "muted m-right-line" },
          there ? t("Manages {name}", { name: host }) : mayText(d.right)))),
      more, list.node),
    ticked: () => box.checked,
    pick: async () => (manage.checked ? { id: d.id, right: "manage" }
      : { id: d.id, sandboxes: await list.settle() }),
  };
}

// The part of the Devices page. page: local (a local session), known() the
// names of the sandboxes and the devices here, null when they do not read,
// say(text, error), reload(). open(n) tells how many have yet to sign in.
export function handoverPart(page) {
  const node = el("div", { class: "m-cards", "data-part": "handover", hidden: true });
  let hosts = [];
  let waiting = 0;

  function render() {
    const parts = [];
    if (waiting) {
      parts.push(el("div", { class: "m-row" },
        el("p", { class: "m-state m-grow" }, waiting === 1 ? t("1 device has yet to sign in")
          : t("{n} devices have yet to sign in", { n: waiting })),
        button(t("Withdraw"), "", withdraw, { "data-action": "devices.handover_withdraw", "data-key": "withdraw" })));
    }
    if (hosts.length) {
      if (!page.local) {
        parts.push(el("p", { class: "muted" },
          t("Taken over from here, every device only plays. Only the host itself lets one manage.")));
      }
      for (const h of hosts) {
        parts.push(el("div", { class: "m-row" },
          button(t("Take devices over from {name}", { name: h.name }), "", () => start(h),
            { "data-action": "devices.handover_start", "data-key": `handover-${h.address}` }),
          el("span", { class: "muted mono" }, h.address)));
      }
    }
    const active = node.contains(document.activeElement) ? document.activeElement.dataset.key : null;
    node.replaceChildren(...(parts.length ? [el("section", { class: "card m-card" }, parts)] : []));
    node.hidden = !parts.length;
    const again = active && [...node.querySelectorAll("[data-key]")].find((n) => n.dataset.key === active);
    if (again) again.focus();
  }

  async function withdraw() {
    try {
      await api.del("auth/handover/invites");
    } catch (err) {
      page.say(refusal(err), true);
      return;
    }
    page.say(t("Withdrawn: the devices taken over no longer sign in by themselves."));
    await page.reload();
  }

  // A flow that already runs with this host goes on, as after a reload.
  async function start(host) {
    let flow;
    try {
      flow = await api.get("auth/handover");
      if (!running(flow) || flow.address !== host.address) {
        flow = await api.post("auth/handover", { address: host.address });
      }
    } catch (err) {
      page.say(said(err, host.name), true);
      return;
    }
    page.say("");
    openFlow(flow, host);
  }

  function openFlow(first, { name, address }) {
    const head = () => [el("h2", {}, t("Take devices over from {name}", { name })),
      el("p", { class: "muted mono" }, address)];
    const layer = openDialog(head());
    const box = layer.node.firstChild;
    let shown = "";
    const end = (text, error) => {
      closeDialog(layer);
      page.say(text, error);
    };
    const cancel = () => {
      closeDialog(layer);
      api.del("auth/handover").catch(() => {});
    };
    const cancelButton = () => button(t("Cancel"), "", cancel,
      { "data-back": true, "data-action": "devices.handover_cancel" });
    const draw = (content) => {
      append(clear(box), [head(), content]);
      focusFirst(layer.node);
    };
    const show = async (flow) => {
      if (flow.state === shown || !layer.node.isConnected) return;
      shown = flow.state;
      if (flow.state === "waiting") {
        draw([
          el("p", {}, t("Allow it on {name}: in the tray or on the Devices page there.", { name })),
          el("p", { class: "m-code mono" }, String(flow.check)),
          el("p", { class: "muted" }, t("Both ends show this number.")),
          el("div", { class: "m-actions" }, cancelButton()),
        ]);
      } else if (flow.state === "listed") {
        await list(flow.devices);
      } else if (flow.state === "denied") {
        end(t("{name} denied it.", { name }), true);
      } else {
        end(t("The request on {name} expired. Ask again.", { name }), true);
      }
    };

    async function list(devices) {
      if (!devices.length) {
        api.del("auth/handover").catch(() => {});
        end(t("{name} has no devices to take over.", { name }), false);
        return;
      }
      const known = await page.known();
      if (!known) {
        // Read again with the next poll.
        shown = "";
        return;
      }
      const errors = el("p", { class: "error", role: "alert" });
      const go = el("button", { type: "submit", class: "primary", "data-focus": true,
        "data-action": "devices.handover_take" }, t("Take over"));
      let busy = false;
      const sync = () => { go.disabled = busy || !rows.some((r) => r.ticked()); };
      const rows = devices.map((d) => pickRow(d, name, known.names, known.devices, () => sync()));
      const take = async (event) => {
        event.preventDefault();
        if (busy) return;
        busy = true;
        errors.textContent = "";
        sync();
        try {
          const picks = [];
          for (const row of rows.filter((r) => r.ticked())) picks.push(await row.pick());
          await api.post("auth/handover/take", { devices: picks });
          end(t("Taken over. Each device signs in here by itself while {name} is on.", { name }), false);
          await page.reload();
          return;
        } catch (err) {
          if (err && OVER.includes(err.code)) {
            end(said(err, name), true);
            await page.reload();
            return;
          }
          errors.textContent = said(err, name);
        }
        busy = false;
        sync();
      };
      draw([
        el("p", { class: "m-state" }, t("Go on only if you have just allowed this on {name} ({address}).", { name, address })),
        el("p", {}, t("Browsers and Moonlight sign in here anew, with a code or a PIN.")),
        el("form", { class: "m-form", onsubmit: take },
          rows.map((r) => r.node),
          el("p", { class: "muted" }, t("With no sandbox ticked a device opens none.")),
          errors,
          el("div", { class: "m-actions" }, go, cancelButton())),
      ]);
    }

    show(first).catch((err) => end(refusal(err), true));
    every(layer.node, POLL_MS, async () => {
      if (shown !== "waiting" && shown !== "") return;
      const flow = await api.get("auth/handover");
      await show(flow);
    });
  }

  // Once, for this opening of the page. A search that fails finds nobody.
  async function search() {
    const [found, flow] = await Promise.all([
      api.get("auth/handover/hosts").then((r) => r.hosts, () => []),
      api.get("auth/handover").catch(() => ({ state: "none" })),
    ]);
    hosts = found;
    // One the CLI or an earlier page began, at an address nobody announces.
    if (running(flow) && !hosts.some((h) => h.address === flow.address)) {
      hosts.push({ name: flow.host, address: flow.address });
    }
    render();
  }

  return {
    node,
    search,
    open: (n) => {
      if (n === waiting) return;
      waiting = n;
      render();
    },
  };
}
