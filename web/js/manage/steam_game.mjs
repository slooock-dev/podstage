// An installed Steam game in a dialog of its own: which sandboxes show it,
// whose session starts with it, its update and its end. Each change is
// written at once. Only a game podstage installed has Remove; one of the
// desktop's Steam has Update where the host takes it (canUpdate).

import { api } from "../api.mjs";
import { el } from "../dom.mjs";
import { focus, focusables } from "../focus.mjs";
import { t, tk } from "../i18n.mjs";
import { ask, closeDialog, openDialog } from "./shell.mjs";
import { canUpdate, openOrder, orderKey, selection, showsApp, startsOther }
  from "./steam_model.mjs";
import { button, check, enc, refusal, sizeText } from "./util.mjs";

// host: game(), boxes(), work(), account(), games() as they are now;
// order(body) resolves with true or the refusal; changed() after a write;
// closed(). Returns {update()}, for when one of them changed.
export function openSteamGame(appid, host) {
  const first = host.game();
  if (!first) return null;
  let layer = null;
  let library = null;
  let busy = false;
  let boxes = host.boxes();
  let sig = "";

  const facts = el("p", { class: "muted" });
  const status = el("p", { class: "m-detail error", role: "status" });
  const rows = el("div", { class: "m-panel" });
  const actions = el("div", { class: "m-actions" });
  const close = button(t("Close"), "", () => closeDialog(layer), { "data-back": true, "data-key": "close" });

  // -- the sandboxes -----------------------------------------------------------

  async function patch(box, body) {
    if (busy) return;
    busy = true;
    status.textContent = "";
    try {
      const now = await api.patch(`sandboxes/${enc(box.name)}`, body);
      boxes = boxes.map((b) => (b.name === now.name ? now : b));
      host.changed();
    } catch (err) {
      status.textContent = refusal(err);
    }
    busy = false;
    draw(true);
  }

  function show(box, on) {
    const apps = selection(box, appid, on, library);
    if (apps) return patch(box, { apps });
    status.textContent = t("The last game of a sandbox cannot be taken out of it.");
    return draw(true);
  }

  async function start(box, on) {
    const other = on ? startsOther(box, appid, library, host.games()) : "";
    if (other && !await ask(t("Start with this sandbox?"), [
      t("{sandbox} starts with {name} now. Only one game can start with a sandbox.",
        { sandbox: box.name, name: other }),
    ], [[t("Yes"), true, true, { "data-key": "start-yes" }]])) return draw(true);
    // A selection has to name what the session starts with.
    const body = { autostart_app: on ? appid : null };
    if (on && !showsApp(box, appid)) body.apps = box.apps.concat(appid);
    return patch(box, body);
  }

  function startBox(box, shown) {
    const { box: input, node } = check(t("Start with this sandbox"),
      { "data-action": "games.steam_start", "data-key": `start:${box.name}` },
      () => start(box, input.checked));
    input.checked = box.autostart_app === appid;
    input.disabled = !shown || busy;
    return node;
  }

  function boxRow(box) {
    const shown = showsApp(box, appid);
    const { box: input, node } = check(box.name,
      { "data-action": "games.steam_shown", "data-key": `shown:${box.name}` },
      () => show(box, input.checked));
    input.checked = shown;
    input.disabled = busy;
    return el("div", { class: "m-appears-row" }, node, startBox(box, shown));
  }

  function sandboxRows(g) {
    if (g.place === "sandbox") {
      const own = boxes.filter((b) => g.sandboxes.includes(b.name));
      return [
        el("p", { class: "muted" }, t("It lies in {sandbox} and shows there alone.",
          { sandbox: g.sandboxes.join(", ") })),
        ...own.map((b) => startBox(b, true)),
      ];
    }
    return [
      el("h3", {}, t("In these sandboxes")),
      ...boxes.map(boxRow),
      boxes.some((b) => !b.apps.length) ? el("p", { class: "muted" },
        t("Once a game is taken out of a sandbox that shows all of them, games installed later are added there by hand."))
        : null,
    ].filter(Boolean);
  }

  // -- its update and its end --------------------------------------------------

  async function order(body) {
    const taken = await host.order({ appid, sandbox: host.account(), ...body });
    status.textContent = taken === true ? "" : taken;
    return taken === true;
  }

  async function remove(g) {
    const saves = g.prefix ? check(t("Delete its saves in {sandbox} too", { sandbox: host.account() }),
      { "data-action": "games.steam_remove", "data-key": "remove-saves" }, null) : null;
    const go = await ask(t("Remove {name}?", { name: g.name }), [
      g.size_bytes ? t("{size} get free.", { size: sizeText(g.size_bytes) }) : null,
      t("Files in the game's own folder go with it in every sandbox: mods, and the saves some games keep there."),
      saves ? t("Other saves in the sandbox stay, unless they go with it. Steam Cloud keeps what it has.") : null,
      saves ? saves.node : null,
    ].filter(Boolean), [[t("Remove"), true, false, { class: "danger", "data-key": "remove-yes",
      "data-action": "games.steam_remove" }]]);
    if (!go) return;
    if (await order({ action: "remove", prefix: Boolean(saves && saves.box.checked) })) closeDialog(layer);
  }

  // -- drawing -----------------------------------------------------------------

  function draw(force) {
    const g = host.game();
    // It is gone: removed here or by somebody else.
    if (!g) return closeDialog(layer);
    const open = openOrder(host.work(), appid);
    const now = JSON.stringify([g, open, boxes, busy, library !== null]);
    if (now === sig && !force) return undefined;
    sig = now;
    const active = document.activeElement;
    const key = layer && layer.node.contains(active) ? active.dataset.key : null;
    const update = open ? tk(orderKey(open)) : g.update === "waiting" ? t("Update waiting") : "";
    facts.textContent = [g.size_bytes ? sizeText(g.size_bytes) : "", update,
      g.place === "desktop" ? t("in the desktop's Steam library") : ""].filter(Boolean).join(" | ");
    rows.replaceChildren(...(library ? sandboxRows(g) : [el("p", { class: "muted" },
      t("Reading the sandboxes ..."))]));
    actions.replaceChildren(...[
      !open && canUpdate(g) ? button(t("Update"), "primary",
        () => order({ action: "update" }),
        { "data-action": "games.steam_update", "data-key": "update" }) : null,
      g.removable && !open ? button(t("Remove"), "danger", () => remove(g),
        { "data-action": "games.steam_remove", "data-key": "remove" }) : null,
      close,
    ].filter(Boolean));
    if (key && !layer.node.contains(document.activeElement)) {
      focus(focusables(layer.node).find((n) => n.dataset.key === key) || close);
    }
    return undefined;
  }

  async function read() {
    try {
      const [all, steam] = await Promise.all([api.get("sandboxes"), api.get("steam/library")]);
      boxes = all.sandboxes.filter((b) => b.steam);
      library = steam.apps;
    } catch (err) {
      status.textContent = refusal(err);
      return;
    }
    draw(true);
  }

  layer = openDialog([el("h2", {}, first.name), facts, rows, status, actions]);
  layer.cleanup.push(host.closed);
  draw(true);
  focus(close);
  read();
  return { update: () => { if (layer.node.isConnected) draw(false); } };
}
