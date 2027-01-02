// What the Steam tab of the Games page shows, without the DOM: plain
// functions over GET steam/games, State.steam and the sandbox list. A text
// comes back as [key, params] for tk() (i18n.mjs). K marks the fixed texts
// for the catalog.
import { K } from "./games_model.mjs";

const OPEN = ["waiting", "running"];

export const isOpen = (order) => OPEN.includes(order.state);

// The order of this app, a failed one too; null without one.
export function orderOf(work, appid) {
  return ((work && work.orders) || []).find((o) => o.appid === appid) || null;
}

// The open order of this app, null without one.
export function openOrder(work, appid) {
  const order = orderOf(work, appid);
  return order && isOpen(order) ? order : null;
}

// The update of this game waits and can be ordered: of what podstage
// installed, and of a game of the desktop's Steam where the host takes it.
export function canUpdate(g) {
  return g.installed && (g.updatable || g.removable) && g.update === "waiting";
}

// What sends a failed order once more, to the sandbox it was for.
export function again(order) {
  return { action: order.action, appid: order.appid, sandbox: order.sandbox, prefix: Boolean(order.prefix) };
}

// The installed games whose update waits and can be ordered.
export function updates(games, work) {
  return games.filter((g) => canUpdate(g) && !openOrder(work, g.appid));
}

// The head of the order strip.
export function orderTitle(work) {
  if (work.orders.some((o) => o.state === "running")) return [K("Running now"), {}];
  return [work.orders.some(isOpen) ? K("Waiting") : K("Not done"), {}];
}

// Why no open order is worked on; null while one is, or none is open.
export function waitKey(work) {
  if (!work.orders.some(isOpen) || work.orders.some((o) => o.state === "running")) return null;
  switch (work.waits) {
    case "session": return [K("Waits until nobody plays."), {}];
    case "desktop_steam": return [K("Waits until Steam on the desktop is closed."), {}];
    case "sandbox_steam": return [K("Waits until the sandbox's Steam on the desktop is closed."), {}];
    default: return [K("Starts in a moment."), {}];
  }
}

const DOING = {
  install: [K("is being installed"), K("will be installed")],
  update: [K("is being updated"), K("will be updated")],
  remove: [K("is being removed"), K("will be removed")],
};

// What an order does, or why it failed: a sentence of the host's catalog.
export function orderKey(order) {
  if (!isOpen(order)) return [order.why || K("Steam did not manage it."), {}];
  const words = DOING[order.action] || DOING.install;
  return [words[order.state === "running" ? 0 : 1], {}];
}

// How much of an order is done, 0 to 1; null while Steam names no size.
export function orderShare(order) {
  if (!order.total_bytes || order.done_bytes === undefined || order.done_bytes === null) return null;
  return Math.min(1, order.done_bytes / order.total_bytes);
}

// The sandbox shows a game that lies where every sandbox can.
export function showsApp(box, appid) {
  return !box.apps.length || box.apps.includes(appid);
}

// What the sandbox has to select so that it shows this app, or no longer
// does. Without a selection it shows every game of library. null: the last
// one of a selection cannot go, an empty one shows every game.
export function selection(box, appid, on, library) {
  const now = box.apps.length ? box.apps : library.map((app) => app.appid);
  if (on) return showsApp(box, appid) ? box.apps : now.concat(appid);
  const left = now.filter((id) => id !== appid);
  return left.length ? left : null;
}

// The name of the other game the session of this sandbox starts with, "".
export function startsOther(box, appid, library, games) {
  if (box.autostart_app) {
    if (box.autostart_app === appid) return "";
    const app = library.find((a) => a.appid === box.autostart_app);
    return app ? app.name : String(box.autostart_app);
  }
  if (!box.autostart_game) return "";
  const own = games.find((g) => g.id === box.autostart_game);
  return own ? own.name : box.autostart_game;
}
