// Invite page: the code is embedded in the form; signing in posts it. Opening
// the page spends nothing, so a link preview cannot burn the invite.
//
// With a client package (hello.client) on Linux other than Android, the
// client comes first and the browser sign-in folds behind "Use this browser
// instead"; on other systems the client section folds. Without a package
// or a hello answer only the sign-in shows: the download would answer
// no_client_package.
import { t } from "./i18n.mjs";
import { setText, wirePairForm } from "./login.mjs";

// Whether the client is the way for this browser: a Linux desktop or the
// Deck in Desktop Mode, not Android (its user agent names Linux too).
export function clientFirst(ua) {
  return /Linux/.test(ua) && !/Android/.test(ua);
}

function arrange(hello) {
  if (!hello || !hello.client || typeof hello.client !== "object") return;
  setText("code-once", t("Use the client or this browser: the code works once."));
  const form = document.getElementById("invite-form");
  const section = document.getElementById("client-install");
  if (clientFirst(navigator.userAgent)) {
    const browser = document.getElementById("browser-details");
    browser.append(form);
    browser.hidden = false;
  } else {
    // The summary names the section.
    const folded = document.getElementById("client-details");
    section.querySelector("h2").hidden = true;
    folded.append(section);
    folded.hidden = false;
  }
  section.hidden = false;
}

const hello = await wirePairForm(document.getElementById("invite-form"));
setText("code-once", t("The code works once."));
setText("client-title", t("Linux / Steam Deck (Desktop Mode)"));
setText("install-client", t("Install client"));
setText("executable", t("Make it executable, then start it."));
setText("console", t("Or in a console:"));
setText("use-browser", t("Use this browser instead"));
arrange(hello);
