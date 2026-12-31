// The stream page, of the Android app and of a desktop browser. It asks for
// the ticket, plays it, and says why the stream ended. The app's object is
// `podstagePlayer`, the only channel there: messages {type: "ready" | "ended" |
// "close"}. In a browser the web UI behind the tab takes its place (opener.js).

import { desk } from "./desk.js";
import { loadCatalog, t } from "./i18n.js";
import { bitrateKbps, streamFps } from "./mode.js";
import { openerChannel } from "./opener.js";
import { Player } from "./stream.js";
import { readTicket } from "./ticket.js";

const app = window.podstagePlayer || openerChannel();
let player = null;

const say = (type) => app.postMessage(JSON.stringify({ type }));

// The host streams at the ticket's mode; these only size its page's request.
function screenMode() {
  const ratio = window.devicePixelRatio || 1;
  const sides = [window.screen.width, window.screen.height].map((side) => Math.round(side * ratio) & ~1);
  // The app names the display's rate in the page's address; a browser names
  // none, there it is measured.
  const fps = streamFps(app.browser ? app.hz : new URLSearchParams(location.search).get("hz"));
  return { width: Math.max(...sides), height: Math.min(...sides), fps };
}

function ended(message) {
  player = null;
  const back = document.createElement("button");
  back.type = "button";
  back.className = "btn";
  back.textContent = t("Back");
  back.addEventListener("click", () => say("close"));
  const text = document.createElement("p");
  text.setAttribute("role", "alert");
  text.textContent = message;
  document.getElementById("end").replaceChildren(text, back);
  back.focus();
  say("ended");
}

function start(json) {
  if (player) return;
  const ticket = readTicket(json);
  if (!ticket) return ended(t("podstage handed over no stream ticket."));
  const mode = screenMode();
  player = new Player({
    ticket, title: ticket.sandbox, ...mode, bitrateKbps: bitrateKbps(mode), onClose: (message) => ended(message),
    desk: app.browser ? desk : null,
  });
  player.open().catch(() => player?.fail(t("The stream could not be started.")));
}

/// The system back: true while the stream takes it.
window.podstageBack = () => {
  if (!player) return false;
  player.back();
  return true;
};

window.podstageLeave = () => player?.disconnect();

loadCatalog().then(() => {
  app.onmessage = (event) => start(event.data);
  say("ready");
});
