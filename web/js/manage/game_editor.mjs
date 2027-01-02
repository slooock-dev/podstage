// The game editor dialog of the Games page (orig null adds a game by
// hand, adopt names leftover data it takes over, savesOf opens it at the
// saves of that sandbox, "" for shared ones): the form, Save with its
// questions, Hide, Remove and Update from source. Prefix, artwork, own copies
// and save folders are game_prefix.mjs, game_art.mjs, game_own.mjs and
// game_saves.mjs. An action that rewrites the game on the host reopens the
// editor on the game as it is then, so unsaved edits are asked about first.
// host: the page's {sandboxNames, fresh, say, refresh, refocus}.

import { api } from "../api.mjs";
import { el } from "../dom.mjs";
import { focus } from "../focus.mjs";
import { gameKindText, gameStatusText, t, tk } from "../i18n.mjs";
import { withQuestions } from "./addgames.mjs";
import { pickPath } from "./filepicker.mjs";
import { createArt } from "./game_art.mjs";
import { createOwn } from "./game_own.mjs";
import { createPrefix } from "./game_prefix.mjs";
import { createSaves } from "./game_saves.mjs";
import {
  autostartKey, leftOut, lockKey, removeLabelKey, removeQuestionKey, statusCode,
} from "./games_model.mjs";
import { ask, closeDialog, openDialog } from "./shell.mjs";
import { openSourceDiff } from "./takeover.mjs";
import {
  button, dirOf, enc, envText, fieldErrors, field, KINDS, lines, MO2_DELAY_MS, NAME_MAX, parseEnv,
  refusal, textInput,
} from "./util.mjs";

export function openEditor(orig, host, adopt = null, savesOf = null) {
  const isNew = orig === null;
  const names = host.sandboxNames();
  const g = orig || { id: adopt ? adopt.id : "", name: adopt ? adopt.id : "", kind: "proton", target: "",
    args: "", workdir: "", env: {}, compat_tool: "", prefix_mode: "parallel", prefix_path: "",
    prefix_base: "shared", mounts: [], art: {}, host_lock: "", saves: [], own_files: [], art_slots: [],
    problems: [], appears_in: [], sandbox_count: 0, source: "manual", proton_drift_ok: false,
    has_source: false, shared_blocked: "", prefix_shown: "", lock: null, proton_change: null,
    backups: 0 };
  const appears = g.appears_in.map((a) => a.sandbox);
  // The sandbox the per-sandbox calls (MO2 starts, own copies, saves) go
  // through: one the game appears in, else the first one.
  const home = appears[0] || names[0] || "";
  const from = document.activeElement && document.activeElement.dataset
    ? document.activeElement.dataset.key : null;
  let layer = null;
  const art = { ...g.art };

  const name = textInput(g.name, { maxlength: String(NAME_MAX), required: true });
  const kind = el("select", { "data-focus": true },
    KINDS.map((k) => el("option", { value: k }, gameKindText(k))));
  kind.value = g.kind;
  const target = textInput(g.target, { "aria-label": t("Start file") });
  const browseTarget = button(t("Browse …"), "", async () => {
    const path = await pickPath({ title: t("Start file"), kind: "file", start: dirOf(target.value) });
    if (path) {
      target.value = path;
      if (!name.value.trim()) name.value = path.split("/").slice(-2, -1)[0] || "";
      sync();
      followMo2();
    }
  }, { "data-action": "games.target_browse" });
  const args = textInput(g.args, { "aria-label": t("Arguments") });

  // MO2's starts for the start file as typed: the host reads its ini.
  const mo2 = el("select", { "data-focus": true, "aria-label": t("Starts") });
  let mo2Now = null;
  let mo2Timer = 0;
  let mo2Asked = 0;
  function renderMo2(info) {
    mo2Now = info;
    if (!info) {
      mo2.replaceChildren();
      return;
    }
    const titles = [...info.titles];
    if (info.start && !titles.includes(info.start)) titles.unshift(info.start);
    mo2.replaceChildren(...titles.map((title) => el("option", { value: title }, title)),
      el("option", { value: "" }, t("MO2 window")));
    mo2.value = info.start;
  }
  async function loadMo2() {
    if (!home) return;
    mo2Asked += 1;
    const mine = mo2Asked;
    const q = new URLSearchParams({ target: target.value.trim(), args: args.value });
    let info = null;
    try {
      info = (await api.get(`sandboxes/${enc(home)}/mo2?${q}`)).mo2;
    } catch {
      info = null;
    }
    if (mine !== mo2Asked) return;
    renderMo2(info);
    sync();
  }
  function followMo2() {
    clearTimeout(mo2Timer);
    mo2Timer = setTimeout(loadMo2, MO2_DELAY_MS);
  }
  target.addEventListener("input", followMo2);
  args.addEventListener("change", followMo2);
  const mo2Field = field(t("Starts"), mo2);

  const workdir = textInput(g.workdir, { "aria-label": t("Working folder"), placeholder: t("folder of the start file") });
  const browseWorkdir = button(t("Browse …"), "", async () => {
    const path = await pickPath({ title: t("Working folder"), kind: "dir", start: workdir.value || dirOf(target.value) });
    if (path) workdir.value = path;
  }, { "data-action": "games.workdir_browse" });

  // Proton: the build, Accept Proton changes, the marked build change.
  const tool = textInput(g.compat_tool, { "aria-label": t("Compat tool"), placeholder: t("Sandbox default") });
  const driftOk = el("input", { type: "checkbox", "data-focus": true, checked: Boolean(g.proton_drift_ok) });
  const driftHint = t("Runs the shared prefix on Steam's default Proton, whichever build that is.");
  const change = el("div", { class: "m-row" });
  function renderChange() {
    const c = g.proton_change;
    change.hidden = !c;
    if (!c) return;
    change.replaceChildren(el("span", { class: "m-chip m-chip-left_out" },
      t("Proton build changed: {old} → {new}", { old: c.from || "?", new: c.to || "?" })),
    button(t("Dismiss"), "", async () => {
      const dirty = unsaved();
      if (!await discardOk()) return;
      try {
        await api.del(`games/${enc(g.id)}/proton-change`);
      } catch (err) {
        errors.replaceChildren(el("p", {}, refusal(err)));
        return;
      }
      if (dirty) {
        reopen();
        return;
      }
      g.proton_change = null;
      renderChange();
    }, { "data-key": "dismiss-change", "data-action": "games.proton_change_dismiss" }));
  }
  const toolField = el("div", { class: "m-panel" },
    field(t("Compat tool"), tool),
    el("label", { class: "m-check", title: driftHint }, driftOk, t("Accept Proton changes")),
    change);
  // An umu game's Wine prefix is a desktop prefix used in place.
  const prefix = textInput(g.prefix_mode === "desktop" ? g.prefix_path : "", { "aria-label": t("Wine prefix") });
  const browsePrefix = button(t("Browse …"), "", async () => {
    const path = await pickPath({ title: t("Wine prefix"), kind: "dir", start: prefix.value });
    if (path) prefix.value = path;
  }, { "data-action": "games.prefix_browse" });
  const prefixField = el("div", { class: "m-field" }, el("span", { class: "m-caption" }, t("Wine prefix")),
    el("div", { class: "m-row" }, prefix, browsePrefix));

  const env = el("textarea", { rows: "3", "data-focus": true, spellcheck: "false",
    placeholder: "DXVK_HUD=fps", "aria-label": t("Environment") });
  env.value = envText(g.env);
  const mounts = el("textarea", { rows: "3", "data-focus": true, spellcheck: "false",
    placeholder: "/opt/games/example\n/opt/games/example/data:rw", "aria-label": t("Folders in the session") });
  mounts.value = (g.mounts || []).join("\n");
  const addFolder = button(t("Add folder …"), "", async () => {
    const path = await pickPath({ title: t("Add folder …"), kind: "dir", start: dirOf(target.value) });
    if (path) mounts.value = [...lines(mounts.value), path].join("\n");
  }, { "data-action": "games.folder_add" });
  const lock = textInput(g.host_lock, { "aria-label": t("Warn if this runs on the desktop"),
    placeholder: t("process pattern (regex), e.g. [g]ame[.]exe") });

  const errors = el("div", { class: "error", role: "alert" });
  const ownCopies = createOwn({ g, isNew, names, appears, home, errors, values,
    form: { kind, prefix, mounts, target } });
  const saves = createSaves({ g, isNew, appears, home, at: savesOf });

  // An action that rewrites the game on the host opens the editor again on
  // the game as it is then: unsaved form edits are lost, so it asks first.
  function unsaved() {
    return Object.keys(changed(values())).length > 0 || appearsChanged() || autostartChanged().length > 0;
  }

  // true when the form holds no edit or they may go.
  async function discardOk() {
    if (!unsaved()) return true;
    return await ask(t("Unsaved changes"), [t("Discard the changes to this game?")],
      [[t("Yes"), "yes", true]]) === "yes";
  }

  async function reopen(text, error) {
    const now = await host.fresh(g.id);
    closeDialog(layer);
    if (text) host.say(text, error);
    if (now) openEditor(now, host);
  }

  // -- appears in: per sandbox shown, autostart and status
  const shownBoxes = new Map();
  const autoBoxes = new Map();
  const appearsRows = el("div", { class: "m-panel" });
  for (const sb of names) {
    const a = g.appears_in.find((x) => x.sandbox === sb) || null;
    const shown = el("input", { type: "checkbox", "data-focus": true, "data-action": "games.appears_in",
      checked: isNew || Boolean(a), "aria-label": sb });
    const auto = el("input", { type: "checkbox", "data-focus": true, "data-action": "games.autostart",
      checked: Boolean(a && a.autostart) });
    shown.addEventListener("change", () => {
      auto.disabled = !shown.checked;
      if (!shown.checked) auto.checked = false;
    });
    auto.disabled = !shown.checked;
    shownBoxes.set(sb, shown);
    autoBoxes.set(sb, auto);
    // "autostart" is the box beside it: not said twice.
    const status = a ? [a.status === "autostart" ? "" : gameStatusText(a.status),
      leftOut(a) ? t("left out: {reason}", { reason: t(a.left_out) }) : ""]
      .filter(Boolean).join(" | ") : "";
    // A hidden or left out game needs the whole row, also with one sandbox.
    const full = names.length > 1 || (!isNew && (!a || Boolean(leftOut(a))));
    appearsRows.append(full
      ? el("div", { class: "m-appears-row" },
        el("label", { class: "m-check" }, shown, sb),
        el("label", { class: "m-check" }, auto, t(autostartKey(names.length))),
        el("span", { class: a && (a.left_out || a.status === "path_missing") ? "warn" : "muted" }, status))
      : el("label", { class: "m-check" }, auto, t(autostartKey(names.length))));
  }
  const appearsCard = el("div", { class: "m-panel" },
    names.length > 1 ? el("h3", {}, t("Appears in")) : null, appearsRows);
  appearsCard.hidden = !names.length;

  function appearsNow() {
    return names.filter((sb) => shownBoxes.get(sb).checked);
  }

  function appearsChanged() {
    const now = appearsNow();
    const was = isNew ? names : appears;
    return now.length !== was.length || now.some((n) => !was.includes(n));
  }

  // [[sandbox, on]] of the autostart boxes that differ from the host's.
  function autostartChanged() {
    return names.flatMap((sb) => {
      const a = g.appears_in.find((x) => x.sandbox === sb);
      const was = Boolean(a && a.autostart);
      const now = autoBoxes.get(sb).checked;
      return now !== was && (now || shownBoxes.get(sb).checked) ? [[sb, now]] : [];
    });
  }

  const artBlock = createArt({ g, isNew, art, errors, start: () => target.value });
  const prefixBlock = createPrefix({ g, isNew, discardOk, unsaved,
    running: (on) => { editorCancel.disabled = on; },
    reopen: (text) => reopen(text, false) });

  const code = isNew ? "" : statusCode(g, names.length);
  const lockText = isNew || !lockKey(g) ? "" : tk(lockKey(g));
  const statusLine = el("p", { class: code === "path_missing" ? "warn" : "muted", role: "status",
    hidden: !code && !lockText }, [lockText, code ? gameStatusText(code) : ""].filter(Boolean).join(" | "));
  const problems = el("div", { class: "m-panel" }, g.problems.map((p) => el("p", { class: "warn" }, p)));

  function sync() {
    const k = kind.value;
    toolField.hidden = k === "native";
    prefixField.hidden = k !== "umu";
    mo2Field.hidden = !mo2Now || k !== "proton";
    const locked = g.prefix_mode === "desktop" && k === "proton";
    saves.setLocked(locked, k);
    ownCopies.show();
  }
  kind.addEventListener("change", sync);
  target.addEventListener("input", sync);
  prefix.addEventListener("input", ownCopies.show);
  mounts.addEventListener("input", ownCopies.show);

  function values() {
    const k = kind.value;
    const out = {
      name: name.value.trim(),
      kind: k,
      target: target.value.trim(),
      args: args.value.trim(),
      workdir: workdir.value.trim(),
      compat_tool: k === "proton" || k === "umu" ? tool.value.trim() : "",
      proton_drift_ok: k !== "native" && driftOk.checked,
      env: parseEnv(env.value),
      mounts: lines(mounts.value),
      host_lock: lock.value.trim(),
      art: { ...art },
      own_files: ownCopies.files(),
      saves: saves.value(),
    };
    // A path makes the prefix a desktop prefix; clearing it leaves for the
    // base mode (a save clearing it without one stays on the desktop).
    const wine = k === "umu" ? prefix.value.trim() : "";
    const inPlace = g.prefix_mode === "desktop";
    if (wine && (!inPlace || wine !== g.prefix_path)) {
      out.prefix_mode = "desktop";
      out.prefix_path = wine;
    } else if (!wine && inPlace && k === "umu" && g.prefix_path) {
      out.prefix_mode = g.prefix_base;
      out.prefix_path = "";
    }
    if (!mo2Field.hidden && mo2Now && mo2.value !== mo2Now.start) out.mo2_start = mo2.value;
    return out;
  }

  // Only what changed: a field the page does not show keeps its value.
  function changed(data) {
    if (isNew) return data;
    const out = {};
    for (const [key, value] of Object.entries(data)) {
      if (key === "mo2_start" || key === "prefix_mode" || key === "prefix_path"
          || JSON.stringify(value) !== JSON.stringify(g[key])) {
        out[key] = value;
      }
    }
    return out;
  }

  let saving = false;
  let saved = false;
  async function save() {
    if (saving) return;
    saving = true;
    errors.replaceChildren();
    const data = values();
    if (!data.name || !data.target) {
      errors.replaceChildren(el("p", {}, t("A game needs a name and a start file.")));
      saving = false;
      return;
    }
    const body = changed(data);
    // An add takes no MO2 start: it is set on the added game.
    const start = isNew ? body.mo2_start : undefined;
    if (isNew) delete body.mo2_start;
    if (appearsChanged()) body.appears_in = appearsNow();
    const autostart = autostartChanged();
    let res = null;
    try {
      if (isNew || Object.keys(body).length) {
        res = await withQuestions((confirm) => (isNew
          ? api.post("games", { ...body, ...(adopt ? { id: adopt.id, adopt_data: true } : {}), confirm })
          : api.patch(`games/${enc(g.id)}`, { ...body, confirm })), data.name);
        if (res === null) return;
      }
    } catch (err) {
      errors.replaceChildren(...fieldErrors(err).map((msg) => el("p", {}, msg)));
      return;
    } finally {
      saving = false;
    }
    // Autostart is the sandbox's, set per sandbox after the game is
    // written; a refusal there leaves the game saved and is said.
    const notes = [t("Saved. Applied at the next session start.")];
    const id = res ? res.game.id : g.id;
    let failed = false;
    if (start !== undefined) {
      try {
        const res = await withQuestions((confirm) => api.patch(`games/${enc(id)}`, { mo2_start: start, confirm }), data.name);
        if (res === null) notes.push(t("MO2 start not changed."));
      } catch (err) {
        failed = true;
        notes.push(fieldErrors(err).join(" "));
      }
    }
    for (const [sb, on] of autostart) {
      try {
        const res = await withQuestions((confirm) => api.patch(`sandboxes/${enc(sb)}/games/${enc(id)}`,
          { autostart: on, confirm }), data.name);
        if (res === null) notes.push(t("{sandbox}: autostart not changed.", { sandbox: sb }));
      } catch (err) {
        failed = true;
        notes.push(`${sb}: ${fieldErrors(err).join(" ")}`);
      }
    }
    saved = true;
    closeDialog(layer);
    if (res && res.library_rw.length) {
      notes.push(t("{sandboxes} now write game updates to the host library (library_rw).",
        { sandboxes: res.library_rw.join(", ") }));
    }
    // The host adds the folders behind the links the start needs.
    const linked = res ? res.game.mounts.filter((m) => !data.mounts.includes(m)) : [];
    if (linked.length) {
      notes.push(t("Sessions get {folder} as well, read-only: the start needs it through a link.",
        { folder: linked.join(", ") }));
    }
    if (res && res.pinned) notes.push(t("Proton pinned to {tool}.", { tool: res.pinned }));
    if (res && res.unpinned) notes.push(t("No Proton on the host to pin: it runs on umu-run's own."));
    for (const msg of (res && res.own_errors) || []) notes.push(msg);
    host.say(notes.join(" "), failed || Boolean(res && res.own_errors.length));
    await host.refresh(true);
  }

  // Remove from every sandbox; the shared prefix and its saves go only
  // when asked.
  function remove() {
    let dialog = null;
    const dropPrefix = el("input", { type: "checkbox", "data-focus": true });
    const go = button(tk(removeLabelKey(g)), "danger", async () => {
      if (go.disabled) return;
      go.disabled = true;
      try {
        const res = await api.del(`games/${enc(g.id)}`, { delete_prefix: dropPrefix.checked });
        closeDialog(dialog);
        closeDialog(layer);
        const errors = [...(res.own_errors || []), ...(res.prefix_error ? [res.prefix_error] : [])];
        host.say(errors.length ? errors.join(" ") : t("'{name}' removed.", { name: g.name }), errors.length > 0);
      } catch (err) {
        closeDialog(dialog);
        errors.replaceChildren(el("p", {}, refusal(err)));
        return;
      }
      await host.refresh(true);
    }, { "data-key": "remove-yes", "data-action": "games.remove" });
    const cancel = button(t("Cancel"), "", () => closeDialog(dialog), { "data-back": true });
    dialog = openDialog([
      el("h2", {}, t("Remove game")),
      el("p", { "data-key": "remove-question" }, tk(removeQuestionKey(g))),
      el("p", { class: "muted" }, t("Game files stay.")),
      g.prefix_mode === "shared"
        ? el("label", { class: "m-check" }, dropPrefix, t("Also delete the shared prefix and its save snapshots"))
        : null,
      el("div", { class: "m-actions" }, go, cancel)]);
    focus(cancel);
  }

  async function hide() {
    if (!await discardOk()) return;
    const sb = await ask(t("Hide in this sandbox"), [t("Hide {name} in:", { name: g.name })],
      appears.map((s, i) => [s, s, i === 0]));
    if (!sb) return;
    try {
      await api.patch(`sandboxes/${enc(sb)}/games/${enc(g.id)}`, { shown: false });
    } catch (err) {
      errors.replaceChildren(el("p", {}, refusal(err)));
      return;
    }
    reopen(t("{name} hidden in {sandbox}.", { name: g.name, sandbox: sb }), false);
  }

  async function fromSource() {
    if (!await discardOk()) return;
    if (await openSourceDiff(g)) reopen(t("Updated from the source."), false);
  }

  const editorCancel = el("button", { type: "button", "data-focus": true, "data-back": true,
    "data-action": "games.art_discard", onclick: () => closeDialog(layer) }, t("Cancel"));
  const status = g.lock ? el("p", { class: "warn" }, tk(lockKey(g))) : null;
  // Update from source reads the record a source keeps (has_source).
  const updatable = !isNew && Boolean(g.has_source);
  const form = el("form", { class: "m-form", onsubmit: (event) => {
    event.preventDefault();
    save();
  } },
  status,
  field(t("Name"), name),
  field(t("Kind"), kind),
  el("div", { class: "m-field" }, el("span", { class: "m-caption" }, t("Start file")),
    el("div", { class: "m-row" }, target, browseTarget)),
  field(t("Arguments"), args),
  mo2Field,
  el("div", { class: "m-field" }, el("span", { class: "m-caption" }, t("Working folder")),
    el("div", { class: "m-row" }, workdir, browseWorkdir)),
  toolField,
  prefixField,
  prefixBlock.card,
  appearsCard,
  statusLine,
  problems,
  ownCopies.node,
  el("h3", {}, t("Folders in the session")),
  mounts,
  el("p", { class: "muted" }, t("Start file, working folder and prefix are mounted already. One folder per line; ':rw' to write.")),
  el("div", { class: "m-actions" }, addFolder),
  field(t("Environment"), env),
  field(t("Warn if this runs on the desktop"), lock),
  el("h3", {}, t("Artwork")),
  artBlock.node,
  saves.nodes.head,
  saves.nodes.locked,
  saves.nodes.rows,
  el("div", { class: "m-actions" }, saves.nodes.add, saves.nodes.find),
  saves.nodes.state,
  prefixBlock.backups,
  errors,
  el("div", { class: "m-actions" },
    el("button", { type: "submit", class: "primary", "data-focus": true,
      ...(isNew ? { "data-action": "games.add_manual" } : { "data-action": "games.save" }) }, t("Save")),
    updatable ? button(t("Update from source"), "", fromSource,
      { "data-key": "update-from-source", "data-action": "games.source_check" }) : null,
    !isNew && appears.length > 1 ? button(t("Hide in this sandbox"), "", hide,
      { "data-key": "hide", "data-action": "games.hide" }) : null,
    isNew ? null : button(tk(removeLabelKey(g)), "danger", remove, { "data-key": "remove", "data-action": "games.remove" }),
    editorCancel));

  renderChange();
  prefixBlock.render();
  ownCopies.render();
  artBlock.render();
  saves.render();
  sync();
  layer = openDialog([el("h2", {}, isNew ? t("Add game") : g.name), form]);
  layer.node.querySelector(".m-dialog-box").classList.add("m-dialog-wide");
  layer.cleanup.push(() => setTimeout(() => host.refocus(from), 0));
  // Closed without Save: the host drops the uploads staged for this editor.
  layer.cleanup.push(() => {
    clearTimeout(mo2Timer);
    if (!saved) artBlock.discard();
  });
  if (g.status_error) errors.replaceChildren(el("p", {}, t("Status unknown: {msg}", { msg: g.status_error })));
  const savesShown = saves.load();
  if (savesOf !== null) savesShown.then(saves.reveal);
  prefixBlock.loadBackups();
  loadMo2();
}

