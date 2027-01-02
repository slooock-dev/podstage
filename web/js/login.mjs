// Sign-in form of the login and invite pages: exchanges the invite code for
// a device token. The token arrives as an HttpOnly cookie; this module never
// reads or stores it.
//
// The login page also asks for access without a code when hello announces
// access_requests, as the client does: the device name is the form's, the
// check number shows until the host answers, polls run every POLL_MS. The
// poll sends cookie: true, so an allowed answer sets the HttpOnly cookie and
// its body carries no token. The poll secret lives in this module only.
//
// A browser that is signed in already goes on to where its link led
// (goOnSignedIn).

import { sleep } from "./api.mjs";
import { bindKeys } from "./focus.mjs";
import { loadCatalog, pickLang, t } from "./i18n.mjs";

const POLL_MS = 2000;
// The client's wait: past it the request has expired on the host too.
const REQUEST_WAIT_MS = 300000;
// When this page last went on by itself, in sessionStorage: sent back here
// at once, it stays instead of going round for ever.
const WENT_ON_KEY = "podstage.login_went_on";
const WENT_ON_MS = 10000;

const MESSAGES = {
  bad_code: () => t("Wrong code."),
  no_invite: () => t("Code expired or used. Create a new invite on the host."),
  bad_device: () => t("Device name: 1 to 40 characters."),
};

export function setText(key, text) {
  for (const node of document.querySelectorAll(`[data-text="${key}"]`)) node.textContent = text;
}

function localise() {
  setText("code", t("Code"));
  setText("device", t("Device name"));
  setText("sign-in", t("Sign in"));
  setText("get-code", t("Get a code: Add device on the host."));
  setText("add-device", t("Add this device"));
  setText("no-code", t("No code? Ask the host for access with the device name above."));
  setText("request-access", t("Request access"));
  setText("cancel", t("Cancel"));
  const hostLine = document.querySelector('[data-text="host-line"]');
  if (hostLine) hostLine.textContent = t("podstage at {host}", { host: hostLine.dataset.host });
}

// hello (open) names the host and the desktop's language; without an
// answer the page stays in the browser's language.
async function loadHello() {
  try {
    const resp = await fetch("/api/v1/hello");
    return resp.ok ? await resp.json() : null;
  } catch {
    return null;
  }
}

// Returns hello (null without an answer) once the page is in its language.
export async function wirePairForm(form) {
  bindKeys();
  const error = form.querySelector('[data-role="error"]');
  const button = form.querySelector('button[type="submit"]');
  form.addEventListener("submit", async (event) => {
    event.preventDefault();
    error.textContent = "";
    button.disabled = true;
    const data = new FormData(form);
    try {
      const resp = await fetch("/api/v1/auth/pair", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        credentials: "same-origin",
        body: JSON.stringify({ code: data.get("code"), device: data.get("device") }),
      });
      if (resp.ok) {
        location.replace("/");
        return;
      }
      const body = await resp.json().catch(() => ({}));
      const message = MESSAGES[body.error && body.error.code];
      error.textContent = message ? message() : t("Sign-in failed ({status}).", { status: resp.status });
    } catch {
      error.textContent = t("The host does not answer.");
    }
    button.disabled = false;
  });
  const hello = await loadHello();
  await loadCatalog(pickLang(hello));
  localise();
  const title = document.querySelector('[data-role="title"]');
  if (title && hello && hello.host) title.textContent = t("podstage on {host}", { host: hello.host });
  return hello;
}

// -- access request --------------------------------------------------------------

const REQUEST_REFUSALS = {
  requests_off: () => t("The host takes no access requests. Sign in with a code."),
  too_many: () => t("Wait a few minutes, then ask again."),
  request_pending: () => t("Another device is waiting for an answer. Try again in a few minutes."),
  bad_device: () => t("Device name: 1 to 40 characters."),
};

const ANSWERS = {
  denied: () => t("Access denied on the host."),
  expired: () => t("The request expired. Ask again."),
  unknown: () => t("The host dropped the request. Ask again."),
};

function post(path, body, keepalive) {
  return fetch(path, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    credentials: "same-origin",
    body: JSON.stringify(body),
    keepalive: Boolean(keepalive),
  });
}

// Shows the request section under form when hello announces access
// requests. One request at a time; Cancel and leaving the page withdraw it
// (best effort: left behind, it holds the host's one pending slot until it
// expires).
export function wireRequest(form, hello) {
  const section = document.getElementById("request-access");
  if (!section || !hello || hello.access_requests !== true) return;
  const part = (role) => section.querySelector(`[data-role="${role}"]`);
  const ask = part("request");
  const cancel = part("cancel");
  const waiting = part("waiting");
  const check = part("check");
  const error = part("request-error");
  const signIn = form.querySelector('button[type="submit"]');
  let live = null;

  const show = (on) => {
    ask.hidden = on;
    cancel.hidden = !on;
    waiting.hidden = !on;
    check.hidden = !on;
    signIn.disabled = on;
    form.elements.device.readOnly = on;
    if (!on) check.textContent = "";
    (on ? cancel : ask).focus();
  };
  const withdraw = (keepalive) => {
    const req = live;
    live = null;
    if (req) post("/api/v1/auth/request/cancel", { id: req.id, poll: req.poll }, keepalive).catch(() => {});
  };
  const finish = (text) => {
    live = null;
    show(false);
    error.textContent = text;
  };

  async function wait(req) {
    const deadline = Date.now() + REQUEST_WAIT_MS;
    while (live === req) {
      await sleep(POLL_MS);
      if (live !== req) return;
      let state = "pending";
      try {
        const resp = await post("/api/v1/auth/request/poll", { id: req.id, poll: req.poll, cookie: true });
        if (resp.ok) state = (await resp.json()).state;
      } catch {
        // No answer: tried again until the wait ends.
      }
      if (live !== req) return;
      if (state === "allowed") {
        live = null;
        location.replace("/");
        return;
      }
      if (state !== "pending") {
        finish((ANSWERS[state] || ANSWERS.unknown)());
        return;
      }
      if (Date.now() >= deadline) {
        withdraw(false);
        finish(ANSWERS.expired());
        return;
      }
    }
  }

  ask.addEventListener("click", async () => {
    error.textContent = "";
    const device = String(form.elements.device.value || "").trim();
    if (!device) {
      error.textContent = t("Enter a device name.");
      form.elements.device.focus();
      return;
    }
    ask.disabled = true;
    let resp;
    let body = {};
    try {
      resp = await post("/api/v1/auth/request", { device });
      body = await resp.json().catch(() => ({}));
    } catch {
      ask.disabled = false;
      error.textContent = t("The host does not answer.");
      return;
    }
    ask.disabled = false;
    if (!resp.ok) {
      const message = REQUEST_REFUSALS[body.error && body.error.code];
      error.textContent = message ? message() : t("Sign-in failed ({status}).", { status: resp.status });
      return;
    }
    live = { id: body.id, poll: body.poll };
    waiting.textContent = t("Waiting for approval on the host …");
    check.textContent = t("Compare on the host: {check}", { check: body.check });
    show(true);
    wait(live);
  });
  cancel.addEventListener("click", () => {
    withdraw(false);
    finish("");
  });
  window.addEventListener("pagehide", () => withdraw(true));
  // Back from the page cache the request is withdrawn already.
  window.addEventListener("pageshow", (event) => {
    if (event.persisted && !cancel.hidden) finish("");
  });
  section.hidden = false;
}

// The service answers this page at /local when a local ticket does not
// trade (wrong, used, old, or not this desktop's user): one line, the
// same for every reason. The address with the ticket leaves the history.
function localTicketFailed(form) {
  if (location.pathname !== "/local") return;
  history.replaceState(null, "", "/login");
  form.querySelector('[data-role="error"]').textContent =
    t("This link does not open podstage any more. Run podstage open again.");
}

// Whether `/` opens for this browser. Signed out it answers with its
// redirect to this page, which `manual` does not follow.
async function signedIn() {
  try {
    const resp = await fetch("/", { redirect: "manual", cache: "no-store", credentials: "same-origin" });
    return resp.ok;
  } catch {
    return false;
  }
}

function wentOnJustNow() {
  try {
    const now = Date.now();
    if (now - Number(sessionStorage.getItem(WENT_ON_KEY)) < WENT_ON_MS) return true;
    sessionStorage.setItem(WENT_ON_KEY, String(now));
    return false;
  } catch {
    // Storage disabled: a loop could not be seen, so the page stays.
    return true;
  }
}

// A link another program or site opens comes without the SameSite=Strict
// cookie, silently: a signed-in browser is redirected here. This page's own
// request carries it, so it asks once and goes on. `/` is the only page that
// redirects here, and the browser keeps the link's fragment (`#devices`)
// across the redirect: the address is always one of this host.
async function goOnSignedIn() {
  if (await signedIn() && !wentOnJustNow()) location.replace(`/${location.hash}`);
}

const loginForm = document.getElementById("login-form");
if (loginForm) {
  goOnSignedIn();
  wirePairForm(loginForm).then((hello) => {
    localTicketFailed(loginForm);
    wireRequest(loginForm, hello);
  });
}
