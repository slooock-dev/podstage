// The web front end's translations: the desktop catalog, served as
// /static/i18n/<lang>.json (open: the sign-in pages load it before the
// device holds a token). English is the source and the lookup key, so a
// missing entry or an unloaded catalog shows the English text.
//
// Call sites pass a string literal as the first argument of t():
// tests/test_i18n.py collects them to check de.py for orphans. A computed
// argument is invisible to that check.

let texts = {};
let codes = {};
let gameStatus = {};
let gameKind = {};
let current = "en";

// Two-letter code of the browser's first language, "en" without one.
export function browserLang() {
  const tags = navigator.languages && navigator.languages.length
    ? navigator.languages : [navigator.language || "en"];
  return String(tags[0] || "en").slice(0, 2).toLowerCase();
}

// The desktop's explicit language (hello.lang), else the browser's.
export function pickLang(hello) {
  return (hello && hello.lang) || browserLang();
}

async function fetchCatalog(lang) {
  const resp = await fetch(`/static/i18n/${encodeURIComponent(lang)}.json`, {
    headers: { Accept: "application/json" },
  });
  return resp.ok ? resp.json() : null;
}

// Loads the catalog for lang, English when the host has none for it.
// Returns the language now active. A failed load keeps the English source
// texts and leaves blockerText with the server's detail strings.
export async function loadCatalog(lang) {
  let data = null;
  try {
    data = await fetchCatalog(lang);
    if (!data && lang !== "en") data = await fetchCatalog("en");
  } catch {
    data = null;
  }
  if (data) {
    texts = data.texts || {};
    codes = data.codes || {};
    gameStatus = data.game_status || {};
    gameKind = data.game_kind || {};
    current = data.lang || "en";
  }
  document.documentElement.lang = current;
  return current;
}

export function lang() {
  return current;
}

// Lookup, then replacement of each {key} that vars holds; a placeholder
// without a value stays as written.
export function t(text, vars) {
  const out = Object.prototype.hasOwnProperty.call(texts, text) ? texts[text] : text;
  if (!vars) return out;
  return out.replace(/\{(\w+)\}/g, (whole, key) =>
    Object.prototype.hasOwnProperty.call(vars, key) ? String(vars[key]) : whole);
}

// The sentence for a blocker code; the server's English detail for a code
// this front end's host did not send a sentence for.
export function blockerText(code, detail) {
  const sentence = codes[code];
  return sentence === undefined ? detail || code : t(sentence);
}

// The label of a game status or kind code (core.games.entry_status,
// config.GAME_KINDS); the code itself for one the catalog lacks.
export function gameStatusText(code) {
  const label = gameStatus[code];
  return label === undefined ? code : t(label);
}

export function gameKindText(code) {
  const label = gameKind[code];
  return label === undefined ? code : t(label);
}
