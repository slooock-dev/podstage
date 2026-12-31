// The stream page in a browser tab. The Android app has an object of its own
// (`podstagePlayer`); here the web UI that opened the tab takes its place, over
// postMessage. The web UI's origin is no secret the opener tells: this page and
// the web UI share host and port, https here and http there. A page of another
// site that opens this one never gets a message and cannot hand one over.
//
// The page takes one ticket, once. A flag in the tab's storage, never the
// ticket, tells a reload from a fresh tab. A tab without a web UI behind it says
// what to do.

import { t } from "./i18n.js";
import { measuredRate } from "./mode.js";
import { decodableCodecs } from "./stream.js";

const TAKEN = "stream-taken";
const LEFT = "stream-left";
// Back here this soon after the way to the web UI was taken: the browser
// turned its address into this page's.
const CIRCLE_MS = 60000;
const OPENER_LOOK_MS = 1000;

const webUi = () => `http://${location.host}`;

// The tab's storage is off where the browser blocks site data.
const kept = (key) => {
  try { return sessionStorage.getItem(key); } catch { return null; }
};
const keep = (key, value) => {
  try { sessionStorage.setItem(key, value); } catch { /* A reload then finds no opener. */ }
};

/// True where WebTransport takes the hash of a certificate, which is how the
/// stream's own is trusted: the options are read before the address is.
function pinsCertificates() {
  let read = false;
  try {
    new WebTransport("", { get serverCertificateHashes() { read = true; return undefined; } });
  } catch { /* No address. */ }
  return read;
}

/// Whether this browser plays the stream. Asked of its features, never of its
/// name. The host may still encode none of the codecs, which it says itself.
export async function plays() {
  return typeof WebTransport !== "undefined" && pinsCertificates() && (await decodableCodecs()).length > 0;
}

/// Shows `lines`, then `button`, in place of what the page showed.
function show(lines, button) {
  const texts = lines.map((line) => {
    const node = document.createElement("p");
    node.textContent = line;
    return node;
  });
  texts[0]?.setAttribute("role", "status");
  document.getElementById("end").replaceChildren(...texts, ...(button ? [button] : []));
}

function wayBack() {
  const link = document.createElement("a");
  link.className = "btn";
  link.href = `${webUi()}/`;
  link.textContent = t("Open podstage");
  link.addEventListener("click", () => keep(LEFT, String(Date.now())));
  return link;
}

/// What a tab that gets no ticket says.
function alone(text) {
  if (Date.now() - Number(kept(LEFT)) < CIRCLE_MS) {
    // No link: it led back here a moment ago.
    show([
      t("The browser changes podstage's address to https and lands on this page again. podstage itself is plain http."),
      t("Allow http for {host} in the browser's settings, or switch off its https setting: Always use secure connections in Chrome and Edge, HTTPS-Only Mode in Firefox. Then open {address}.",
        { host: location.host, address: webUi() }),
    ]);
    return;
  }
  show([
    text,
    t("Got here by podstage's own address? Then the browser changed http to https: allow http for {host} in its settings.",
      { host: location.host }),
  ], wayBack());
}

/// The web UI behind this tab, with the interface of the app's object: `start`
/// on "ready", `onmessage({data})` with the ticket, `hz` the measured rate.
export function openerChannel() {
  const opener = window.opener;
  const channel = { browser: true, hz: null, onmessage: null, postMessage };
  let look = null;

  const tell = (message) => opener.postMessage(message, webUi());

  function take(event) {
    if (event.source !== opener || event.origin !== webUi() || typeof event.data !== "string") return;
    window.removeEventListener("message", take);
    clearInterval(look);
    keep(TAKEN, "1");
    // The tab needs it no more, and whatever it shows later must not have it.
    window.opener = null;
    document.getElementById("end").replaceChildren();
    channel.onmessage(event);
  }

  async function start() {
    if (kept(TAKEN)) return alone(t("This tab's stream is over. Press Play here in podstage again."));
    if (!opener || opener.closed) return alone(t("This page plays the stream podstage hands over. Open podstage and press Play here."));
    if (!await plays()) {
      show([t("This browser cannot play the stream. Chrome, Edge and Firefox from version 155 can.")]);
      tell({ type: "unsupported" });
      return;
    }
    channel.hz = await measuredRate();
    window.addEventListener("message", take);
    show([
      t("Waiting for podstage …"),
      t("Starting a session takes a moment. If podstage asks something, answer it in its own tab."),
    ]);
    look = setInterval(() => {
      if (!opener.closed) return;
      clearInterval(look);
      window.removeEventListener("message", take);
      alone(t("The podstage page behind this tab is gone. Open podstage and press Play here."));
    }, OPENER_LOOK_MS);
    tell({ type: "ready", hz: channel.hz });
  }

  function close() {
    window.close();
    // A tab no script opened stays: it goes to the web UI.
    setTimeout(() => {
      keep(LEFT, String(Date.now()));
      location.replace(`${webUi()}/`);
    }, 300);
  }

  function postMessage(json) {
    const { type } = JSON.parse(json);
    if (type === "ready") start();
    if (type === "close") close();
  }

  return channel;
}
