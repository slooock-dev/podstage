// The tab row of the Sessions page: the standard sandbox first, one tab per
// other running session, "+" last, and why "+" is disabled. Buttons are kept
// and patched, so a tab that holds the focus keeps it while the row changes
// around it. A focused tab that goes, or a focused "+" that gets disabled,
// hands the focus to "+", or to the last sandbox tab while "+" is disabled.
// The reason has a line of its own as tall as its longest sentence at any
// width: a poll that shows or hides it moves nothing below.

import { el } from "../dom.mjs";
import { focus } from "../focus.mjs";
import { t } from "../i18n.mjs";
import { button } from "./util.mjs";

// on: pick(name), add(). refusals: every sentence update() may show.
export function tabRow(on, refusals) {
  const list = el("div", { class: "m-tabs", role: "tablist" });
  // Visible text: a title never shows on touch or gamepad.
  // All sentences share one grid cell, so the tallest sets the height.
  const lines = refusals.map((text) => el("span", { class: "m-unshown" }, text));
  const reason = el("p", { class: "muted m-tabs-reason", id: "session-new-reason" }, lines);
  const node = el("div", { class: "m-tabbar" }, list, reason);
  const plus = button("+", "", () => on.add(), { role: "tab", "data-action": "session.new",
    "data-key": "tab:+", "aria-label": t("New session") });
  const tabs = new Map();

  function tab(name) {
    if (!tabs.has(name)) {
      tabs.set(name, button(name, "", () => on.pick(name),
        { role: "tab", "data-action": "session.tab", "data-key": `tab:${name}` }));
    }
    return tabs.get(name);
  }

  function mark(b, selected) {
    b.className = selected ? "primary" : "";
    b.setAttribute("aria-selected", selected ? "true" : "false");
  }

  // names: the sandbox tabs in order. selected: one of them, else "+" is.
  // refusal: why "+" adds nothing, "" while it does.
  function update(names, selected, refusal) {
    const items = [...names.map(tab), plus];
    const active = list.contains(document.activeElement) ? document.activeElement : null;
    // Before any focus move: a disabled button takes no focus.
    plus.disabled = Boolean(refusal);
    plus.title = refusal || t("New session");
    for (const line of lines) line.className = line.textContent === refusal ? "" : "m-unshown";
    if (refusal) plus.setAttribute("aria-describedby", reason.id);
    else plus.removeAttribute("aria-describedby");
    const shown = [...list.children];
    const moved = items.length !== shown.length || items.some((b, i) => b !== shown[i]);
    if (moved) list.replaceChildren(...items);
    if (active && (moved || active.disabled)) {
      const kept = items.includes(active) && !active.disabled;
      const next = kept ? active : plus.disabled ? items[items.length - 2] : plus;
      // A "+" a poll disables must not scroll the page back to the row.
      if (active.disabled) next.focus({ preventScroll: true });
      else focus(next);
    }
    for (const name of names) mark(tab(name), name === selected);
    mark(plus, !names.includes(selected));
  }

  return { node, update };
}
