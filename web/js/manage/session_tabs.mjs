// The tab row of the Sessions page: the standard sandbox first, one tab per
// other running session, "+" last. Buttons are kept and patched, so a tab
// that holds the focus keeps it while the row changes around it.

import { el } from "../dom.mjs";
import { focus } from "../focus.mjs";
import { t } from "../i18n.mjs";
import { button } from "./util.mjs";

// on: pick(name), add().
export function tabRow(on) {
  const node = el("div", { class: "m-tabs", role: "tablist" });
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
    const shown = [...node.children];
    if (items.length !== shown.length || items.some((b, i) => b !== shown[i])) {
      const active = node.contains(document.activeElement) ? document.activeElement : null;
      node.replaceChildren(...items);
      if (active) focus(items.includes(active) ? active : plus);
    }
    for (const name of names) mark(tab(name), name === selected);
    mark(plus, !names.includes(selected));
    plus.disabled = Boolean(refusal);
    plus.title = refusal || t("New session");
  }

  return { node, update };
}
