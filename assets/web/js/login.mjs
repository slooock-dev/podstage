// Sign-in form of the login and invite pages: exchanges the invite code for
// a device token. The token arrives as an HttpOnly cookie; this module never
// reads or stores it.

import { bindKeys } from "./focus.mjs";
import { loadCatalog, pickLang, t } from "./i18n.mjs";

const MESSAGES = {
  bad_code: () => t("Wrong code."),
  no_invite: () => t("No valid code. Create a new one with podstage web invite."),
  bad_device: () => t("Device name: 1 to 40 characters, no control characters."),
};

function setText(key, text) {
  for (const node of document.querySelectorAll(`[data-text="${key}"]`)) node.textContent = text;
}

function localise() {
  setText("code", t("Code"));
  setText("device", t("Device name"));
  setText("sign-in", t("Sign in"));
  setText("get-code", t("Get a code:"));
  setText("add-device", t("Add this device"));
  setText("deck-title", t("Linux / Steam Deck (Desktop Mode)"));
  setText("install-client", t("Install client"));
  setText("console", t("Or in a console:"));
  setText("no-package", t("This host serves no client for Linux / Steam Deck."));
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
  showDeckInstall(hello);
}

// The invite page's Deck section: only when the host serves a client
// package (hello.client), else the note. No answer leaves both hidden.
function showDeckInstall(hello) {
  const section = document.getElementById("deck-install");
  const none = document.getElementById("deck-none");
  if (!section || !none || !hello) return;
  const served = Boolean(hello.client && typeof hello.client === "object");
  section.hidden = !served;
  none.hidden = served;
}

const loginForm = document.getElementById("login-form");
if (loginForm) wirePairForm(loginForm);
