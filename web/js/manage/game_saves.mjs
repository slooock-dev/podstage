// The save folders block of the game editor: the folder pairs, their sync
// state and the actions on it (resolve, sync, restore), and the search for
// save folders in a prefix. One vault per game when its prefix is shared,
// else one per sandbox. The editor's form reads the pairs through value().

import { api } from "../api.mjs";
import { el } from "../dom.mjs";
import { focus, focusables } from "../focus.mjs";
import { t, tk } from "../i18n.mjs";
import { pickPath } from "./filepicker.mjs";
import { savesLabelKeys, snapshotText } from "./games_model.mjs";
import { ask, closeDialog, openDialog } from "./shell.mjs";
import { button, enc, JOB_DONE, jobRefusal, refusal, runJob, sandboxPick, sizeText, textInput, when } from "./util.mjs";

// g: the game as listed, isNew, appears: its sandboxes, home: the sandbox
// the calls go through, at: the sandbox whose saves show first, if any.
// Returns the nodes the form places and the hooks the editor calls.
export function createSaves({ g, isNew, appears, home, at }) {

  const scope = g.prefix_mode === "shared" ? "shared" : "sandbox";
  const savesSandbox = sandboxPick(scope === "shared" ? [] : appears, t("Sandbox"));
  if (scope === "shared") savesSandbox.hidden = true;
  savesSandbox.setAttribute("data-action", "games.saves_sandbox");
  if (at && appears.includes(at)) savesSandbox.value = at;
  const head = el("div", { class: "m-row" }, el("h3", { class: "m-grow" }, t("Saves")), savesSandbox);
  const pairRows = el("div", { class: "m-panel" });
  let pairs = g.saves.map((p) => ({ host: p.host, sandbox: p.sandbox }));
  let selectedPair = -1;
  const addPair = button(t("Add folder pair"), "", () => {
    pairs.push({ host: "", sandbox: "" });
    selectedPair = pairs.length - 1;
    renderPairs();
  });
  const findSaves = button(t("Find save folder …"), "", () => openSaveScan(), { "data-action": "games.saves_find" });
  const savesLocked = el("p", { class: "muted" }, t("From the desktop: saves are the desktop's, no sync"));
  const savesState = el("div", { class: "m-panel" });

  function vaultSandbox() {
    return (scope === "shared" ? home : savesSandbox.value) || home;
  }

  function renderPairs() {
    pairRows.replaceChildren(...pairs.map((pair, i) => {
      const host = textInput(pair.host, { "aria-label": t("Host folder"), placeholder: t("Host folder") });
      const inside = textInput(pair.sandbox, { "aria-label": t("Path in the session"),
        placeholder: t("derived from the host folder") });
      host.addEventListener("input", () => { pair.host = host.value; });
      inside.addEventListener("input", () => { pair.sandbox = inside.value; });
      for (const node of [host, inside]) node.addEventListener("focus", () => { selectedPair = i; });
      const browse = button(t("Browse …"), "", async () => {
        const path = await pickPath({ title: t("Save folder on the host"), kind: "dir", start: pair.host });
        if (path) {
          pair.host = path;
          host.value = path;
        }
      }, { "data-action": "games.saves_browse" });
      const drop = button("✕", "", () => {
        pairs = pairs.filter((p) => p !== pair);
        selectedPair = -1;
        renderPairs();
      }, { "aria-label": t("Remove folder pair"), title: t("Remove folder pair") });
      return el("div", { class: `m-pair-row${i === selectedPair ? " m-selected" : ""}` },
        el("div", { class: "m-row" }, host, browse, drop), inside);
    }));
  }

  let stateSandbox = "";

  async function loadSaves() {
    if (isNew || !g.saves.length || !home) {
      savesState.replaceChildren();
      return;
    }
    let st;
    // The actions of the shown state go to the sandbox it came from.
    const from = vaultSandbox();
    try {
      st = await api.get(`sandboxes/${enc(from)}/games/${enc(g.id)}/saves`);
    } catch (err) {
      savesState.replaceChildren(el("p", { class: "error" }, refusal(err)));
      return;
    }
    stateSandbox = from;
    renderSavesState(st);
  }
  savesSandbox.addEventListener("change", () => loadSaves());

  async function savesAction(action, arg) {
    savesState.querySelectorAll("button").forEach((b) => { b.disabled = true; });
    let msg = "";
    try {
      msg = (await api.post(`sandboxes/${enc(stateSandbox)}/games/${enc(g.id)}/saves`,
        arg ? { action, arg } : { action })).message;
    } catch (err) {
      msg = refusal(err);
    }
    await loadSaves();
    if (msg) savesState.append(el("p", { class: "muted" }, msg));
  }

  // Keeping a side overwrites the other: asked first.
  async function resolve(label, side) {
    const yes = await ask(tk(label), [t("The other side is overwritten. Its state goes into a snapshot first.")],
      [[tk(label), "yes", true]]);
    if (yes === "yes") await savesAction("resolve", side);
  }

  function renderSavesState(st) {
    const out = [];
    const [keepHost, keepOther] = savesLabelKeys(st.scope, st.sandbox);
    const other = st.scope === "shared" ? "podstage" : st.sandbox;
    const sideName = (side) => (side === "host" ? t("host") : other);
    if (st.status === "conflict") {
      const cs = st.conflicts;
      const hostT = Math.max(0, ...cs.map((c) => c.host_mtime || 0));
      const sbT = Math.max(0, ...cs.map((c) => c.sandbox_mtime || 0));
      out.push(el("p", { class: "warn" }, t("● Conflict")),
        el("p", {}, t("Saves differ: host {host} | {sandbox} {time}",
          { host: when(hostT), sandbox: other, time: when(sbT) })));
      if (st.pending_resolution) {
        out.push(el("p", { class: "muted" }, t("Keeping {side} at the next session start.",
          { side: sideName(st.pending_resolution) })));
      }
      // Resolve needs the sync: with it off the pairs are kept, not synced.
      if (st.save_sync) {
        out.push(el("div", { class: "m-actions" },
          button(tk(keepHost), "", () => resolve(keepHost, "host"),
            { "data-action": "games.saves_keep_host" }),
          button(tk(keepOther), "", () => resolve(keepOther, "sandbox"),
            { "data-action": "games.saves_keep_sandbox" })));
      }
    } else if (st.status === "synced") {
      out.push(el("p", { class: "ok" }, t("Synced {time}", { time: when(st.last_sync) })));
    } else if (st.status === "problem") {
      // A pair that cannot sync or a vault that does not read: the last sync
      // says nothing, the lines below name the problem.
      out.push(el("p", { class: "warn" }, t("Not synced: the lines below say why")));
    } else {
      out.push(el("p", { class: "muted" }, t("Not synced yet")));
    }
    if (!st.save_sync) out.push(el("p", { class: "muted" }, t("Save sync is off: the folders are kept, nothing is synced.")));
    if (st.pending_resolution && st.status !== "conflict") {
      out.push(el("p", { class: "muted" }, t("Pending: keep {side} at the next session start",
        { side: sideName(st.pending_resolution) })));
    }
    if (st.running) {
      out.push(el("p", { class: "muted" }, t("Running in the session since {time}", { time: when(st.running.since) })));
    }
    if (st.save_lock) {
      out.push(el("p", { class: "muted" }, st.save_lock.sandbox
        ? t("The session of {sandbox} syncs these saves now.", { sandbox: st.save_lock.sandbox })
        : t("These saves are synced by another program now.")));
    }
    st.pairs.forEach((p, i) => {
      if (p.missing === "create") {
        out.push(el("p", { class: "muted" }, t("Save folder {n}: {path} is created at the next session start",
          { n: i + 1, path: p.host })));
      } else if (p.missing === "pending") {
        out.push(el("p", { class: "muted" }, t("Pending: save folder {n} waits for its Wine prefix on the host (no drive_c yet)",
          { n: i + 1 })));
      } else if (p.missing) {
        out.push(el("p", { class: "warn" }, t("Save folder {n}: {path} {reason}", { n: i + 1, path: p.host, reason: p.reason })));
      }
    });
    for (const problem of st.problems) out.push(el("p", { class: "warn" }, problem));
    if (st.save_sync) {
      out.push(el("div", { class: "m-actions" }, button(t("Sync now"), "", () => savesAction("sync", ""),
        { "data-action": "games.saves_sync" })));
    }
    if (st.snapshots.length) {
      out.push(el("h3", {}, t("Snapshots")));
      for (const s of st.snapshots) {
        const restore = button(t("Restore"), "", async () => {
          const into = sideName(s.side);
          const yes = await ask(t("Restore snapshot"), [t("Restore the snapshot of {when} into {side}? The current state there goes into a snapshot first.",
            { when: when(s.when), side: into })], [[t("Restore"), "yes", true]]);
          if (yes === "yes") savesAction("restore", s.name);
        }, { "data-action": "games.saves_restore" });
        restore.disabled = !s.side || !st.save_sync;
        out.push(el("div", { class: "m-row" },
          el("span", { class: "m-snap-when", title: s.name }, s.when ? when(s.when) : s.name),
          el("span", { class: "muted m-grow" }, tk(snapshotText(s, other))), restore));
      }
    }
    savesState.replaceChildren(...out);
  }

  // save folder search
  function openSaveScan() {
    let scanLayer = null;
    const prefixPick = el("select", { "data-focus": true, "aria-label": t("Prefix to scan") },
      el("option", { value: "" }, t("This game's prefix")));
    const other = button(t("Other prefix …"), "", async () => {
      const path = await pickPath({ title: t("Wine prefix"), kind: "dir" });
      if (!path) return;
      prefixPick.append(el("option", { value: path }, path));
      prefixPick.value = path;
      scan();
    }, { "data-action": "games.saves_other_prefix" });
    const note = el("p", { class: "muted", role: "status" });
    const rows = el("div", { class: "m-pick-list" });

    async function scan() {
      note.textContent = t("Scanning …");
      rows.replaceChildren();
      const job = await runJob(() => api.post(
        `sandboxes/${enc(vaultSandbox())}/games/${enc(g.id)}/save-candidates`,
        prefixPick.value ? { prefix: prefixPick.value } : {}), (msg) => { note.textContent = msg; });
      if (!job) return;
      if (job.state !== JOB_DONE) {
        note.textContent = t("Scan failed: {msg}", { msg: jobRefusal(job) });
        return;
      }
      const found = job.result.candidates;
      note.textContent = found.length ? "" : (prefixPick.value
        ? t("No folder with files in this prefix's user folders.")
        : t("No Wine prefix yet, the first start creates it. Use Other prefix … or set the folders by hand."));
      rows.replaceChildren(...found.map((c) => button(
        `${c.rel}   ${c.files} | ${sizeText(c.size)} | ${when(c.newest)}`, "m-pick-item", () => {
          let pair = selectedPair >= 0 ? pairs[selectedPair] : null;
          if (!pair) {
            pair = { host: "", sandbox: "" };
            pairs.push(pair);
            selectedPair = pairs.length - 1;
          }
          if (c.host) pair.host = c.host;
          pair.sandbox = c.sandbox;
          renderPairs();
          closeDialog(scanLayer);
        })));
    }

    prefixPick.addEventListener("change", scan);
    scanLayer = openDialog([
      el("h2", {}, t("Find save folder: {name}", { name: g.name || g.id })),
      el("div", { class: "m-row" }, prefixPick, other),
      note, rows,
      el("div", { class: "m-actions" }, el("button", { type: "button", "data-focus": true, "data-back": true,
        onclick: () => closeDialog(scanLayer) }, t("Cancel")))]);
    scanLayer.node.querySelector(".m-dialog-box").classList.add("m-dialog-wide");
    scan();
  }

  return {
    nodes: { head, locked: savesLocked, rows: pairRows, add: addPair, find: findSaves,
      state: savesState },
    load: loadSaves,
    render: renderPairs,
    // Brings the state into view, the focus on its first action.
    reveal() {
      const [first] = focusables(savesState);
      if (first) focus(first);
      head.scrollIntoView({ block: "start" });
    },
    // The pairs the form sends; the game's own list while locked.
    value: () => (!savesLocked.hidden ? g.saves : pairs.filter((p) => p.host.trim() || p.sandbox.trim())
      .map((p) => ({ host: p.host.trim(), sandbox: p.sandbox.trim() }))),
    // A desktop Proton prefix locks the pairs: the saves are the desktop's.
    setLocked(locked, kind) {
      savesLocked.hidden = !locked;
      for (const node of [pairRows, addPair, findSaves]) node.hidden = locked;
      findSaves.disabled = kind === "native" || isNew;
    },
  };
}
