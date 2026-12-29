// The stream page of the Android app. It asks the app for the ticket, plays
// it, and says why the stream ended. The app's object is `podstagePlayer`,
// the only channel: messages {type: "ready" | "ended" | "close"}.

import { loadCatalog, t } from "./i18n.js";
import { Player } from "./stream.js";
import { readTicket } from "./ticket.js";

const app = window.podstagePlayer;
let player = null;

const say = (type) => app.postMessage(JSON.stringify({ type }));

// The host streams at the ticket's mode; these only size its page's request.
function screenMode() {
  const ratio = window.devicePixelRatio || 1;
  const sides = [window.screen.width, window.screen.height].map((side) => Math.round(side * ratio) & ~1);
  return { width: Math.max(...sides), height: Math.min(...sides), fps: 60 };
}

// About 20 Mbit/s at 1920x1080 and 60 fps.
const bitrate = ({ width, height, fps }) =>
  Math.max(5000, Math.min(80000, Math.round((width * height * fps) / 6200)));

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
  if (!ticket) return ended(t("The app handed over no stream ticket."));
  const mode = screenMode();
  player = new Player({
    ticket, title: ticket.sandbox, ...mode, bitrateKbps: bitrate(mode), onClose: (message) => ended(message),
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
