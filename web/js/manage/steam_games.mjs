// The Steam tab of the Games page: the orders the host's Steam works on
// while nobody plays, and the installed games as covers. A cover opens the
// game (steam_game.mjs); what the account of the chosen sandbox owns besides
// is in a dialog (steam_install.mjs). The orders come with the state the
// page polls; the games are asked for while the tab shows, every LIST_MS and
// when an order ended.

import { api } from "../api.mjs";
import { append, el } from "../dom.mjs";
import { focus, focusables } from "../focus.mjs";
import { t, tk } from "../i18n.mjs";
import { openSteamGame } from "./steam_game.mjs";
import { openInstall, orderMeter } from "./steam_install.mjs";
import { again, isOpen, openOrder, orderKey, orderTitle, updates, waitKey } from "./steam_model.mjs";
import { button, enc, refusal, sandboxPick, sizeText } from "./util.mjs";

const LIST_MS = 30000;

// An order the host did not take. The start gate's sentence about the
// desktop's Steam offers to close it; an order never does.
export function orderRefusal(err) {
  if (err && err.code === "desktop_steam") {
    return t("Steam is open on the host's desktop. Close it there and try again.");
  }
  const extra = (err && err.extra) || {};
  if (err && err.code === "no_space" && extra.need_bytes) {
    return t("Not enough space: {need} are needed, {free} are free.",
      { need: sizeText(extra.need_bytes), free: sizeText(extra.free_bytes || 0) });
  }
  return refusal(err);
}

// host: signIn() leads to where a sandbox signs in; games() lists the own
// games. Returns the tab: its node, show(on), update(state, sandboxes).
export function steamTab(host) {
  const s = {
    on: false,
    work: null,
    boxes: [],
    signedIn: [],
    answer: null,
    account: "",
    mark: "",
    askedAt: 0,
    asking: false,
    message: "",
    error: false,
    sig: "",
    opened: null,
  };
  const f = {};

  function say(text, error) {
    s.message = text;
    s.error = Boolean(error);
    render();
  }

  function took(work) {
    s.work = work;
    s.askedAt = 0;
    render();
  }

  // Sends an order. An open dialog says the refusal itself.
  async function order(body) {
    try {
      took(await api.post("steam/orders", body));
      say("", false);
      return true;
    } catch (err) {
      const text = orderRefusal(err);
      if (!s.opened) say(text, true);
      return text;
    }
  }

  async function cancel(appid) {
    try {
      took(await api.del(`steam/orders/${enc(String(appid))}`, {}));
    } catch (err) {
      say(refusal(err), true);
    }
  }

  const account = () => (s.answer && s.answer.sandbox) || "";

  const artUrl = (appid) => `/api/v1/steam/art/${enc(String(appid))}?sandbox=${enc(account())}`;

  // -- the parts ---------------------------------------------------------------

  function orderRow(o) {
    const failed = !isOpen(o);
    const size = o.total_bytes ? sizeText(o.total_bytes) : "";
    return el("div", { class: "m-order" },
      el("span", { class: "m-order-name" }, o.name),
      el("span", { class: failed ? "error" : "muted" }, [tk(orderKey(o)), failed ? "" : size].filter(Boolean).join(", ")),
      orderMeter(o) || el("span", {}),
      el("span", { class: "m-actions" },
        failed ? button(t("Try again"), "", () => order(again(o)), { "data-action": "games.steam_again", "data-key": `again:${o.appid}` }) : null,
        button(failed ? t("Remove from the list") : t("Cancel"), "", () => cancel(o.appid),
          { "data-action": "games.steam_cancel", "data-key": `cancel:${o.appid}`,
            "aria-label": failed ? null : t("Cancel: {name}", { name: o.name }) })));
  }

  function strip() {
    const orders = (s.work && s.work.orders) || [];
    f.strip.hidden = !orders.length;
    if (!orders.length) return f.strip.replaceChildren();
    const waits = waitKey(s.work);
    return f.strip.replaceChildren(...[
      el("h2", {}, tk(orderTitle(s.work))),
      waits ? el("p", { class: "muted", role: "status" }, tk(waits)) : null,
      el("div", { class: "m-orders" }, orders.map(orderRow)),
    ].filter(Boolean));
  }

  function updateText(g) {
    const open = openOrder(s.work, g.appid);
    if (open) return tk(orderKey(open));
    if (g.update === "waiting") return t("Update waiting");
    return g.update === "running" ? t("Update running") : "";
  }

  function tile(g) {
    const update = updateText(g);
    const chips = s.boxes.length > 1
      ? g.sandboxes.map((name) => el("span", { class: "m-chip" }, name)) : [];
    return el("button", {
      type: "button", class: "m-tile", "data-focus": true, "data-key": `app:${g.appid}`,
      "data-action": "games.steam_open", onclick: () => open(g.appid),
    },
    el("span", { class: "m-cover" }, g.art
      ? el("img", { class: "m-cover-img", alt: "", loading: "lazy", src: artUrl(g.appid) })
      : el("span", { class: "m-cover-name" }, g.name)),
    el("span", { class: "m-tile-name" }, g.name),
    g.size_bytes ? el("span", { class: "m-tile-sub muted" }, sizeText(g.size_bytes)) : null,
    update ? el("span", { class: "m-tile-sub warn" }, update) : null,
    chips.length ? el("span", { class: "m-chips" }, chips) : null);
  }

  // -- drawing -----------------------------------------------------------------

  function signature() {
    return JSON.stringify([s.on, s.work, s.answer, s.boxes.map((b) => b.name), s.signedIn, s.message,
      s.error, f.filter.value]);
  }

  function keepFocus(draw) {
    const active = document.activeElement;
    const key = f.node.contains(active) ? active.dataset.key : null;
    draw();
    if (!key || f.node.contains(document.activeElement)) return;
    const items = focusables(f.node);
    focus(items.find((n) => n.dataset.key === key) || f.filter);
  }

  function draw() {
    const signedIn = s.signedIn.length > 0;
    f.none.hidden = signedIn;
    f.body.hidden = !signedIn;
    f.status.textContent = s.message;
    f.status.className = `m-detail ${s.error ? "error" : "muted"}`;
    strip();
    const all = s.answer ? s.answer.games : [];
    const names = s.answer ? s.answer.sandboxes : [];
    f.pick.hidden = names.length < 2;
    if (Array.from(f.select.options).map((o) => o.value).join("\n") !== names.join("\n")) {
      f.select.replaceChildren(...names.map((n) => el("option", { value: n }, n)));
    }
    f.select.hidden = false;
    f.select.value = account();
    const waiting = updates(all, s.work).length;
    f.all.hidden = !waiting;
    f.all.textContent = t("Update all ({n})", { n: waiting });
    const installed = all.filter((g) => g.installed);
    const needle = f.filter.value.trim().toLowerCase();
    const shown = installed.filter((g) => g.name.toLowerCase().includes(needle));
    f.install.hidden = !signedIn || !s.answer;
    f.nothing.hidden = f.install.hidden || installed.length > 0;
    f.filter.hidden = !installed.length;
    f.installed.hidden = !shown.length;
    f.covers.replaceChildren(...shown.map(tile));
    f.empty.hidden = Boolean(s.answer) && (!installed.length || shown.length > 0);
    f.empty.textContent = s.answer ? t("No game has this name.") : t("Reading the games ...");
    if (s.opened) s.opened.update();
  }

  function render() {
    const sig = signature();
    if (sig === s.sig) return;
    s.sig = sig;
    keepFocus(draw);
  }

  // -- the host ----------------------------------------------------------------

  async function load() {
    if (s.asking) return;
    s.asking = true;
    s.askedAt = Date.now();
    const asked = s.account;
    try {
      const answer = await (asked
        ? api.get(`steam/games?sandbox=${enc(asked)}`) : api.get("steam/games"));
      if (asked === s.account) s.answer = answer;
      if (s.error) [s.message, s.error] = ["", false];
    } catch (err) {
      [s.message, s.error] = [refusal(err), true];
    }
    s.asking = false;
    if (asked !== s.account) await load();
    render();
  }

  function update(state, sandboxes) {
    s.work = state.steam || null;
    s.boxes = sandboxes.filter((sb) => sb.steam);
    s.signedIn = state.sandboxes.filter((sb) => sb.steam_login).map((sb) => sb.name);
    if (!s.signedIn.includes(s.account)) s.account = "";
    const orders = (s.work && s.work.orders) || [];
    const mark = JSON.stringify([s.signedIn, orders.map((o) => [o.appid, o.state]), state.config_rev]);
    const due = mark !== s.mark || Date.now() - s.askedAt >= LIST_MS;
    if (s.on && s.signedIn.length && due) {
      s.mark = mark;
      load();
    }
    render();
  }

  function show(on) {
    s.on = on;
    f.node.hidden = !on;
    s.mark = "";
    render();
  }

  // -- one game ----------------------------------------------------------------

  function open(appid) {
    s.opened = openSteamGame(appid, {
      game: () => (s.answer ? s.answer.games : []).find((g) => g.appid === appid && g.installed) || null,
      boxes: () => s.boxes,
      work: () => s.work,
      account,
      games: host.games,
      order,
      changed: () => { s.askedAt = 0; },
      closed: () => { s.opened = null; },
    });
  }

  function install() {
    s.opened = openInstall({
      answer: () => s.answer,
      work: () => s.work,
      account,
      order,
      closed: () => { s.opened = null; },
    });
  }

  // -- mount -------------------------------------------------------------------

  f.status = el("p", { class: "m-detail muted", role: "status" });
  f.none = el("div", { class: "card m-row m-banner", hidden: true },
    el("p", { class: "warn m-grow" },
      t("No sandbox is signed in to Steam. Sign in to install and start its games here.")),
    button(t("Sign in"), "", () => host.signIn(),
      { "data-key": "steam-sign-in", "data-action": "games.steam_sign_in" }));
  f.select = sandboxPick([], t("Account of the sandbox"));
  f.select.setAttribute("data-action", "games.steam_account");
  f.select.dataset.key = "account";
  f.select.addEventListener("change", () => {
    s.account = f.select.value;
    s.answer = null;
    render();
    load();
  });
  f.pick = el("label", { class: "m-field", hidden: true },
    el("span", { class: "m-caption" }, t("Account of the sandbox")), f.select);
  f.filter = el("input", { type: "text", autocomplete: "off", spellcheck: "false", "data-focus": true,
    "data-key": "steam-filter", "data-action": "games.steam_filter", placeholder: t("Filter"),
    "aria-label": t("Filter"), oninput: () => render() });
  f.nothing = el("p", { class: "muted", hidden: true }, t("No games installed yet."));
  f.install = button(t("Install a game …"), "primary", () => install(),
    { hidden: true, "data-key": "install-open", "data-action": "games.steam_install_open" });
  f.all = button("", "primary", () => order({ action: "update", sandbox: account() }),
    { hidden: true, "data-key": "update-all", "data-action": "games.steam_update_all" });
  f.strip = el("section", { class: "card m-card", hidden: true, "aria-live": "off" });
  f.covers = el("div", { class: "m-covers" });
  f.installed = el("section", { class: "m-panel" }, el("h2", {}, t("Installed")), f.covers);
  f.empty = el("p", { class: "placeholder", hidden: true });
  f.body = el("div", { class: "m-panel", hidden: true },
    el("div", { class: "m-row" }, f.pick, f.filter, f.all), f.strip, f.installed, f.empty);
  f.node = append(el("div", { class: "m-steam", hidden: true }), [
    el("div", { class: "m-row" }, el("h1", { class: "m-grow" }, t("Steam games")), f.nothing, f.install),
    f.none, f.status, f.body]);
  return { node: f.node, show, update };
}
