// "Play here" in a browser without the Android app: the stream page in a tab
// of its own. WebTransport and WebCodecs exist on an encrypted page only, so
// the host serves that page over https on this page's own host and port
// (hello.stream_page), with a certificate it signed itself: the browser warns
// once, and a dialog says so before the first time.
//
// The hand-over runs over postMessage between the two tabs. The stream page
// says when it runs; only then this page asks for a ticket, which lives 30 s
// and works once. Both sides check the other's window and origin exactly, and
// the ticket goes nowhere but into that message: not into an address, the
// history, the storage or a log.

import { t } from "./i18n.mjs";

// The dialog was read and a stream page answered.
const KNOWN = "podstage.stream-tab";
// The browser whose stream page said it cannot play. The value is the
// browser's own name for itself, so an update asks again; nothing is read from
// it.
const CANNOT = "podstage.stream-cannot";
const LOOK_MS = 500;
// The person reads the warning meanwhile.
const READY_MS = 300000;

function stored(key) {
  try { return localStorage.getItem(key); } catch { return null; }
}

function store(key, value) {
  try {
    if (value === null) localStorage.removeItem(key);
    else localStorage.setItem(key, value);
  } catch { /* Blocked site data: asked again the next time. */ }
}

// The stream page's {url, origin} for this browser, null inside the Android
// app and where the host serves none by this page's own address.
export function streamPage(scope, hello) {
  if (scope.podstageAndroid || !hello || typeof hello.stream_page !== "string") return null;
  let url = null;
  try {
    url = new URL(hello.stream_page);
  } catch {
    return null;
  }
  const { protocol, host } = scope.location;
  return url.protocol === "https:" && protocol === "http:" && url.host === host
    ? { url: url.href, origin: url.origin } : null;
}

// False once it is known that this browser cannot play the stream. This page
// has the features to look at on localhost only; anywhere else the stream page
// looks, and its answer is kept.
export function canPlay(scope) {
  if (scope.isSecureContext && !(scope.WebTransport && scope.VideoDecoder)) return false;
  return stored(CANNOT) !== scope.navigator.userAgent;
}

// Asks before the first time; true to go on.
async function agreed(page, question) {
  if (stored(KNOWN)) return true;
  return Boolean(await question(t("Play in a new tab"), [
    t("The stream opens in a tab of its own, over https. podstage signs the certificate of that page itself, so the browser warns."),
    t("Go on past the warning once: Advanced, then Proceed in Chrome and Firefox, Continue in Edge. Check that the address is {address}.",
      { address: page.url }),
    t("Chrome and Edge ask again after a week."),
    t("Chrome, Edge and Firefox from version 155 play the stream."),
  ], [[t("Open the tab"), true, true, { "data-action": "session.open_tab", "data-start": true }]]));
}

// Opens the tab, inside the press: a browser blocks it anywhere else. Null
// when the person cancelled, {blocked} when the browser did.
export async function openTab(page, question) {
  if (!await agreed(page, question)) return null;
  const tab = window.open(page.url, "_blank");
  return tab ? { tab } : { blocked: true };
}

// The first message of the stream page in `tab`: {type: "ready", hz} or
// {type: "unsupported"}; null when the tab closes or nothing comes in time.
export function tabReady(tab, page) {
  return new Promise((resolve) => {
    const done = (message) => {
      window.removeEventListener("message", heard);
      clearInterval(look);
      clearTimeout(limit);
      resolve(message);
    };
    function heard(event) {
      if (event.source !== tab || event.origin !== page.origin) return;
      const { type, hz } = event.data || {};
      if (type === "ready") {
        store(KNOWN, "1");
        store(CANNOT, null);
        done({ type, hz });
      } else if (type === "unsupported") {
        store(CANNOT, navigator.userAgent);
        done({ type });
      }
    }
    const look = setInterval(() => {
      if (tab.closed) done(null);
    }, LOOK_MS);
    const limit = setTimeout(() => done(null), READY_MS);
    window.addEventListener("message", heard);
  });
}

// Hands `ticket` to the stream page in `tab`, to that origin only: a tab that
// shows something else by now gets nothing.
export function handOver(tab, page, ticket) {
  tab.postMessage(JSON.stringify(ticket), page.origin);
}
