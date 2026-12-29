// Logs page: the journals of the sessions, all or one sandbox's. GET logs
// every POLL_MS from the last cursor; the first call takes the last
// FIRST_LINES lines. At most KEEP lines stay on the page. Paused, nothing
// is fetched; Resume goes on from the cursor, so no line is lost in between.
// The sandbox choice shows with two or more sandboxes.
//
// A line is host text (any process in the container writes it): it goes in
// as a text node only.

import { api } from "../api.mjs";
import { el } from "../dom.mjs";
import { t } from "../i18n.mjs";
import { every, registerPage } from "./shell.mjs";
import { button, enc, playRefusal } from "./util.mjs";

const POLL_MS = 2000;
const KEEP = 2000;
const FIRST_LINES = 200;
const PAGE_LINES = 1000;

// "HH:MM:SS.mmm" on this browser's clock of the ISO time (with offset) the
// host sends, the whole value when it is no time.
function clock(iso) {
  const at = new Date(iso || "");
  if (Number.isNaN(at.getTime())) return iso || "";
  const pad = (n, width = 2) => String(n).padStart(width, "0");
  return `${pad(at.getHours())}:${pad(at.getMinutes())}:${pad(at.getSeconds())}`
    + `.${pad(at.getMilliseconds(), 3)}`;
}

function mount(content) {
  let cursor = "";
  let first = true;
  let paused = false;
  let chosen = "";
  // Counts choice changes: an answer of the old choice is dropped.
  let generation = 0;
  const out = el("div", { class: "m-log mono", role: "log", tabindex: "0", "data-focus": true });
  const status = el("p", { class: "muted", role: "status" });
  const pick = el("select", { "data-focus": true, "data-action": "logs.session", hidden: true,
    "aria-label": t("Session"), onchange: () => {
      chosen = pick.value;
      cursor = "";
      first = true;
      generation += 1;
      out.replaceChildren();
      fetchLines();
    } }, el("option", { value: "" }, t("All sessions")));
  const pause = button(t("Pause"), "", () => {
    paused = !paused;
    pause.setAttribute("aria-pressed", String(paused));
    pause.textContent = paused ? t("Resume") : t("Pause");
  }, { "aria-pressed": "false", "data-action": "logs.pause" });
  const clearButton = button(t("Clear"), "", () => out.replaceChildren(), { "data-action": "logs.clear" });
  content.append(
    el("div", { class: "m-row" }, el("h1", { class: "m-grow" }, t("Logs")), pick, pause, clearButton),
    status,
    out);

  async function loadChoices() {
    const [list, state] = await Promise.all([api.get("sandboxes"), api.get("state")]);
    const names = list.sandboxes.map((sb) => sb.name);
    for (const s of state.sessions) {
      if (s.sandbox && !s.foreign && !names.includes(s.sandbox)) names.push(s.sandbox);
    }
    pick.replaceChildren(el("option", { value: "" }, t("All sessions")),
      ...names.map((n) => el("option", { value: n }, n)));
    pick.value = chosen;
    pick.hidden = names.length < 2;
  }

  async function fetchLines() {
    if (paused) return;
    const limit = first ? FIRST_LINES : PAGE_LINES;
    const mine = generation;
    let res;
    try {
      res = chosen
        ? await api.get(`logs?sandbox=${enc(chosen)}&cursor=${enc(cursor)}&limit=${limit}`)
        : await api.get(`logs?cursor=${enc(cursor)}&limit=${limit}`);
    } catch (err) {
      status.textContent = playRefusal(err);
      return;
    }
    if (mine !== generation) return;
    status.textContent = "";
    // A pause pressed while the request was out drops nothing.
    first = false;
    cursor = res.cursor || cursor;
    if (!res.lines.length) return;
    const atEnd = out.scrollHeight - out.scrollTop - out.clientHeight < 8;
    const frag = document.createDocumentFragment();
    for (const line of res.lines) {
      frag.append(el("div", { class: "m-log-line" },
        el("span", { class: "muted" }, clock(line.t)), " ",
        chosen ? null : el("span", { class: "muted" }, `${line.sandbox} `), String(line.msg)));
    }
    out.append(frag);
    while (out.childElementCount > KEEP) out.firstElementChild.remove();
    if (atEnd) out.scrollTop = out.scrollHeight;
  }

  loadChoices().catch((err) => { status.textContent = playRefusal(err); });
  every(content, POLL_MS, fetchLines);
}

registerPage("logs", mount);
