// What the Games page and the Add games dialog show, without the DOM. Plain
// functions over the games.list item (joined with its games.status) and the
// games.sources row; a text comes back as [key, params] for t() (the English
// source and its placeholders). No import.
// K marks each fixed text: `cargo xtask catalog` collects the marked
// literals, the page translates with tk().
export const K = (text) => text;
// A text the host supplied (a sandbox's name): shown as it is, never looked
// up in the catalog. The third element tells tk().
const raw = (text) => [text, {}, true];

// The registered sources in display order; a source missing here is not
// offered.
export const SOURCES = ["desktop-steam", "heroic", "lutris", "scan"];
// The dialog's last row: opens the empty editor (config source "manual").
export const BY_HAND = "manual";

function holderOf(item) {
  return item.lock ? item.lock.sandbox || "" : "";
}

// The game's start file is not on the host.
export function isMissing(item) {
  return (item.appears_in || []).some((a) => a.status === "path_missing");
}

// Why the start of a sandbox (an appears_in entry) leaves the game out; ""
// also for a missing start file, which the status says already.
export function leftOut(a) {
  return a.status === "path_missing" ? "" : a.left_out;
}

// [[sandbox, mark]] per sandbox the game appears in; mark "" | "running"
// (its session holds the prefix lock) | "left_out" (that sandbox's start
// leaves the game out) | "needs_login". None with one sandbox: one
// sandbox looks as before the global list.
export function chips(item, sandboxCount) {
  if (sandboxCount < 2) return [];
  const holder = holderOf(item);
  return item.appears_in.map((a) => {
    if (holder && a.sandbox === holder) return [a.sandbox, "running"];
    if (leftOut(a)) return [a.sandbox, "left_out"];
    if (a.status === "needs_login") return [a.sandbox, "needs_login"];
    return [a.sandbox, ""];
  });
}

// The status code a tile and the editor show: the only sandbox's, else
// only a missing path (the desktop's rule); "" shows nothing.
export function statusCode(item, sandboxCount) {
  const appears = item.appears_in || [];
  if (isMissing(item)) return "path_missing";
  return sandboxCount <= 1 && appears.length ? appears[0].status || "" : "";
}

// An open save conflict in the game's vault, or in any sandbox's.
export function hasConflict(item) {
  return (item.saves_status || []).some((v) => v.status === "conflict");
}

// A game with a save folder that syncs: it has a row in the saves view.
export function syncsSaves(item) {
  return Boolean(item.save_sync) && (item.saves || []).length > 0;
}

// The word and the class of a SaveState. One this page does not know shows
// as it is, never as synced.
export function saveState(state) {
  switch (state) {
    case "conflict": return [[K("● Conflict"), {}], "warn"];
    case "problem": return [[K("Cannot sync"), {}], "warn"];
    case "locked": return [[K("Locked: runs on the desktop"), {}], "muted"];
    case "waiting": return [[K("Waiting for its next sync"), {}], "muted"];
    case "synced": return [[K("Synced"), {}], "ok"];
    default: return [raw(state), "warn"];
  }
}

// Marks the tile and counts in the page's "need attention" line.
export function needsAttention(item) {
  return isMissing(item) || hasConflict(item);
}

// A chip's label: the sandbox, with its mark named.
export function chipKey(sandbox, mark) {
  switch (mark) {
    case "left_out": return [K("{sandbox}: left out"), { sandbox }];
    case "needs_login": return [K("{sandbox}: needs login"), { sandbox }];
    case "running": return [K("{sandbox}: running"), { sandbox }];
    default: return raw(sandbox);
  }
}

// "Running in <sandbox>" while the prefix lock is held, null when it is
// free; a holder whose record cannot be read ({}) is "Running elsewhere".
export function lockKey(item) {
  if (!item.lock) return null;
  const holder = holderOf(item);
  return holder ? [K("Running in {session}"), { session: holder }] : [K("Running elsewhere"), {}];
}

const PREFIX_MODES = ["shared", "desktop", "parallel"];
// The English text of core.actions.games.SHARED_BLOCKED.
const SHARED_BLOCKED = "save folder outside the prefix";

// [[mode, enabled, reasonKey]] of the prefix choice. From the desktop is
// set by a source, never picked: it shows only for a game in place, where
// every row is disabled and Detach from the desktop stands in its place.
// Shared is disabled with the reason while shared_blocked is set. A native
// game has no prefix.
export function prefixRows(item) {
  const mode = item.prefix_mode;
  if (item.kind === "native" || !PREFIX_MODES.includes(mode)) return [];
  if (mode === "desktop") {
    const why = K("Detach from the desktop first");
    return [["shared", false, why], ["desktop", false, ""], ["parallel", false, why]];
  }
  const blocked = item.shared_blocked || "";
  if (mode === "shared" || !blocked) return [["shared", true, ""], ["parallel", true, ""]];
  return [["shared", false, blocked === SHARED_BLOCKED ? K("A save folder lies outside the prefix") : blocked],
    ["parallel", true, ""]];
}

// The Remove question; it names the sandbox count from two on.
export function removeQuestionKey(item) {
  const n = item.sandbox_count;
  return n > 1 ? [K("Remove {name} from {n} sandboxes?"), { name: item.name, n }]
    : [K("Remove {name}?"), { name: item.name }];
}

export function removeLabelKey(item) {
  const n = item.sandbox_count;
  return n > 1 ? [K("Remove ({n} sandboxes)"), { n }] : [K("Remove"), {}];
}

// The two sides of a save conflict: a shared game's one vault is
// podstage's, a per-sandbox vault is that sandbox's.
export function savesLabelKeys(scope, sandbox = "") {
  return [[K("Keep host"), {}],
    scope === "shared" ? [K("Keep podstage"), {}] : [K("Keep {sandbox}"), { sandbox }]];
}

// A source as the Add games dialog lists it; editor true: as the editor's
// Source row names it, without " …", where "" (an entry added by hand)
// is By hand; an unknown name shows as it is.
export function sourceLabelKey(name, editor = false) {
  switch (name) {
    case "desktop-steam": return K("Desktop Steam");
    case "heroic": return K("Heroic");
    case "lutris": return K("Lutris");
    case "scan": return editor ? K("Scan folder") : K("Scan folder …");
    case BY_HAND: return editor ? K("By hand") : K("By hand …");
    case "": return editor ? K("By hand") : "";
    default: return name;
  }
}

// Where a listed game comes from: what was added by hand, from a folder or
// from a shortcut of the desktop's Steam is the user's own.
export function originKey(item) {
  return item.source === "heroic" || item.source === "lutris" ? sourceLabelKey(item.source) : K("Own");
}

// [[name, labelKey, count]] of the dialog's source list: each name, then
// By hand. count: the rows listed so far, null before the source was read.
export function sourceRows(names, counts) {
  return [...names, BY_HAND].map((name) => [name, sourceLabelKey(name),
    name !== BY_HAND && Object.prototype.hasOwnProperty.call(counts, name) ? counts[name] : null]);
}

// A host note ({key, params, nested}) as a t() key and its values; a
// nested note fills its placeholder with its own sentence, worded by word().
export function noteKey(note, word) {
  const nested = Object.entries(note.nested || {}).map(([name, inner]) => [name, word(noteKey(inner, word))]);
  return [note.key, { ...note.params, ...Object.fromEntries(nested) }];
}

// The kind of the file a scan row starts (start_kind) as a t() key; one
// this page does not know stays as the host names it.
export function startKindKey(kind) {
  switch (kind) {
    case "script": return K("Shell script");
    case "program": return K("Linux program");
    case "windows-exe": return K("Windows program");
    case "appimage": return K("AppImage");
    case "desktop-entry": return K("named by a desktop entry");
    default: return kind || "";
  }
}

// The scan row `row` with the start file `target` of its start_choices:
// what the row shows for it, and the ref that names it in the batch.
export function withStart(row, target) {
  const choice = (row.start_choices || []).find((c) => c.target === target);
  if (!choice) return row;
  const { target: file, prefix, warnings = [], ...shown } = choice;
  return { ...row, ...shown, warnings, prefix, prefix_choices: prefix ? [prefix] : [],
    ref: { ...row.ref, target: file } };
}

// The note of a candidate row, as pieces joined by "; ": why it cannot be
// added, else that it is listed already, else the source's notes and the
// overlay sandboxes an in-place add switches to library_rw (local: the
// host's own session; a device must have them switched at the host).
export function rowNoteKey(row, word, local) {
  if (row.blocked_note) return [noteKey(row.blocked_note, word)];
  if (row.duplicate) return [[K("already added"), {}]];
  const out = (row.notes || []).map((n) => noteKey(n, word));
  if (switchesSandboxes(row)) {
    out.push([local ? K("From the desktop switches {sandboxes} to library_rw")
      : K("{sandboxes} must switch to library_rw on the host first."),
    { sandboxes: row.sandboxes_note.join(", ") }]);
  }
  return out;
}

// True when adding `row` in place switches sandboxes to library_rw, which
// only the host's own session may (a device's batch answers local_only).
export function switchesSandboxes(row) {
  return Boolean(row.sandboxes_note && row.sandboxes_note.length);
}

// The label of each field Update from source compares
// (core.actions.games.UPDATE_FIELDS).
export const FIELD_LABELS = {
  target: K("Start file"), args: K("Arguments"), workdir: K("Working folder"),
  compat_tool: K("Proton"), env: K("Environment"),
};

// env arrives as sorted K=V lines.
function shown(value) {
  return value ? String(value).split("\n").join(", ") : "-";
}

// "<field>: <old> → <new>" per change of Update from source, in the
// host's order. label(key) shows a field's label (t() on the page); an
// unknown field shows its name.
export function diffLines(changes, label = (key) => key) {
  return (changes || []).map((c) =>
    `${FIELD_LABELS[c.field] ? label(FIELD_LABELS[c.field]) : c.field}: ${shown(c.old)} → ${shown(c.new)}`);
}

// A source row starts checked when it can be added and core does not say
// otherwise (default_pick false: a likely installer); without the key,
// whenever it can be added.
export function defaultPick(row) {
  const usable = !row.blocked && !row.duplicate;
  return usable && ("default_pick" in row ? Boolean(row.default_pick) : true);
}

// The POST games/batch items of the checked rows: which candidate (source
// and ref) and the two choices, never the row's entry fields; the host
// rebuilds every entry from the ref. A save folder is picked only for a
// shared prefix that offers one; a Wine-runner row names the ticked ones by
// their host path (save_pairs).
// A native row has no prefix.
export function batchItems(rows) {
  return rows.map((r) => {
    const shared = r.pick.prefix === "shared";
    const saves = shared && r.pick.saves ? [...r.pick.saves] : [];
    return { source: r.source, ref: r.ref,
      ...(r.pick.prefix ? { prefix: r.pick.prefix } : {}),
      save: Boolean(r.save_hint && shared && r.pick.save),
      ...(saves.length ? { save_pairs: saves } : {}) };
  });
}

// [[labelKey, from_sandbox]] of the Parallel to Shared question: the
// engine's newest prefix ("") first, then each sandbox showing the game.
export function sharedChoices(item) {
  return [[K("Newest (default)"), ""],
    ...(item.appears_in || []).map((a) => [a.sandbox, a.sandbox])];
}

// Shared to Parallel asks whether saves keep syncing only with two or
// more sandboxes showing the game; with fewer there is nothing to sync
// between and keep_sync goes as true.
export function keepSyncAsked(item) {
  return (item.appears_in || []).length >= 2;
}

// The per-sandbox autostart box: "Autostart" beside each sandbox's row,
// "Start with the session" when one sandbox shows the editor alone.
export function autostartKey(sandboxCount) {
  return sandboxCount >= 2 ? K("Autostart") : K("Start with the session");
}

// The questions a failed job asks, from its extra: {codes, extra}, or null
// when it asks none. The English error is never parsed: a reworded text
// would drop the question without a word.
// The confirm codes a refused write asks about, null for any other
// refusal: keep_sync_needed has two answers and is not a confirm, the
// prefix switch asks it (keepSyncQuestion).
export function confirmCodes(err) {
  return err && err.code === "confirm_needed" && err.confirm && err.confirm.length
    ? err.confirm : null;
}

// A prefix switch refused with keep_sync_needed is asked once and sent
// again with keep_sync; once the body carries it the refusal is final.
export function keepSyncQuestion(err, body) {
  return Boolean(err) && err.code === "keep_sync_needed" && body.keep_sync === undefined;
}

const CONFIRM_CODES = ["new_shortcut_id", "autostart_moves", "library_rw"];
export function jobConfirm(job) {
  if (!job || job.code !== "confirm_needed" || !job.extra) return null;
  const codes = (job.extra.confirm || []).filter((code) => CONFIRM_CODES.includes(code));
  return codes.length ? { codes, extra: job.extra } : null;
}

// Why a backup was kept (prefixmove.Backup.why, one of
// prefixmove.BACKUP_WHYS); another text shows as it is.
export function backupWhy(why) {
  switch (why) {
    case "not chosen": return K("not chosen");
    case "copied source": return K("copied source");
    case "replaced": return K("replaced");
    case "umu-run's default folder, another umu game runs in it":
      return K("umu-run's default folder, another umu game runs in it");
    case "umu-run's default folder, an earlier switch kept it":
      return K("umu-run's default folder, an earlier switch kept it");
    default: return why;
  }
}

// What a vault snapshot (a games.saves entry) is: whose state and why it
// was taken, [key, params]; a name of another form shows as it is. other
// is the sandbox's name; the host side is a nested text.
export function snapshotText(snap, other) {
  if (!snap.side) return raw(snap.name);
  const side = snap.side === "host" ? [K("Host"), {}] : other;
  const params = { side };
  if (snap.held) return [K("{side}, kept for the open conflict"), params];
  if (snap.reason === "conflict") return [K("{side}, at a conflict"), params];
  if (snap.reason === "sync") return [K("{side}, before it was overwritten"), params];
  if (snap.reason === "interim") return [K("{side}, while the game ran"), params];
  if (snap.reason === "restore") return [K("{side}, before a restore"), params];
  return [`{side}, ${snap.reason ?? ""}`, params, true];
}
