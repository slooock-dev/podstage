// Logs page: the session container's journal, as the desktop Logs page
// tails it. GET logs every POLL_MS from the last cursor; the first call
// takes the last FIRST_LINES lines. At most KEEP lines stay on the page.
// Paused, nothing is fetched; Resume goes on from the cursor, so no line
// is lost in between (it arrives in pages of PAGE_LINES per poll).
//
// A line is host text (any process in the container writes it): it goes
// in as a text node only.

import { api } from "../api.mjs";
import { el } from "../dom.mjs";
import { t } from "../i18n.mjs";
import { every, registerPage } from "./shell.mjs";

const POLL_MS = 2000;
const KEEP = 2000;
const FIRST_LINES = 200;
const PAGE_LINES = 1000;

// "HH:MM:SS.mmm" of the ISO time the host sends, the whole value when it
// has another shape.
function clock(iso) {
  const m = /T(\d\d:\d\d:\d\d(?:\.\d+)?)/.exec(iso || "");
  return m ? m[1] : iso || "";
}

function mount(content) {
  let cursor = "";
  let first = true;
  let paused = false;
  const out = el("div", { class: "m-log mono", role: "log", tabindex: "0", "data-focus": true });
  const status = el("p", { class: "muted", role: "status" });
  const pause = el("button", { type: "button", "data-focus": true, "aria-pressed": "false",
    onclick: () => {
      paused = !paused;
      pause.setAttribute("aria-pressed", String(paused));
      pause.textContent = paused ? t("Resume") : t("Pause");
    } }, t("Pause"));
  const clearButton = el("button", { type: "button", "data-focus": true,
    onclick: () => out.replaceChildren() }, t("Clear"));
  content.append(
    el("div", { class: "m-row" }, el("h1", { class: "m-grow" }, t("Logs")), pause, clearButton),
    status,
    out);

  async function fetchLines() {
    if (paused) return;
    const limit = first ? FIRST_LINES : PAGE_LINES;
    let res;
    try {
      res = await api.get(`logs?cursor=${encodeURIComponent(cursor)}&limit=${limit}`);
    } catch (err) {
      status.textContent = err.status === 0 ? t("The host does not answer.") : String(err.message || err);
      return;
    }
    status.textContent = "";
    // A pause pressed while the request was out drops nothing: the lines
    // are shown and the cursor moves past them.
    first = false;
    cursor = res.cursor || cursor;
    const lines = res.lines || [];
    if (!lines.length) return;
    const atEnd = out.scrollHeight - out.scrollTop - out.clientHeight < 8;
    const frag = document.createDocumentFragment();
    for (const line of lines) {
      frag.append(el("div", { class: "m-log-line" },
        el("span", { class: "muted" }, clock(line.t)), " ", String(line.msg)));
    }
    out.append(frag);
    while (out.childElementCount > KEEP) out.firstElementChild.remove();
    if (atEnd) out.scrollTop = out.scrollHeight;
  }

  every(content, POLL_MS, fetchLines);
}

registerPage("logs", mount);
