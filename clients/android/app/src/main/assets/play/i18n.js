// The stream page's texts. English is the source and the key; de.json is the
// web UI's catalog, bundled with the app.

let texts = {};

export async function loadCatalog() {
  if (String(navigator.language || "en").slice(0, 2).toLowerCase() !== "de") return;
  try {
    texts = (await (await fetch("./de.json")).json()).texts || {};
  } catch { /* English stays. */ }
}

export function t(key, vars = {}) {
  const text = texts[key] || key;
  return text.replace(/\{(\w+)\}/g, (all, name) => (name in vars ? String(vars[name]) : all));
}

// The host and its stream library say these in English. A text with no entry
// here is shown as received.
const FIXED = [
  [/^This stream's ticket ran out\. Start the stream again\.$/,
    () => t("This stream's ticket ran out. Start the stream again.")],
  [/^A launch of this session is under way\. Try again in a moment\.$/,
    () => t("A launch of this session is under way. Try again in a moment.")],
  [/^The stream was cancelled\.$/, () => t("The stream was cancelled.")],
  [/^The session ends\.$/, () => t("The session ends.")],
  [/^The session ended\.$/, () => t("The session ended.")],
  [/^Another client took over the session\.$/, () => t("Another client took over the session.")],
  [/^Another device streams now\. Stop that stream first\.$/,
    () => t("Another device streams now. Stop that stream first.")],
  [/^A client is starting a session\. Try again in a moment\.$/,
    () => t("A client is starting a session. Try again in a moment.")],
  [/^The session stopped before the browser could attach\.$/,
    () => t("The session stopped before the stream could attach.")],
  [/^The session failed to start\./, () => t("The session failed to start. The host's log says why.")],
  [/^The application failed to start\./, () => t("The application failed to start. The host's log says why.")],
  [/^The session streams .*, which this browser cannot decode\./,
    () => t("This device cannot decode the codec the session streams. Stop the session and start it from here.")],
  [/^This browser can decode none of the codecs this computer encodes\.$/,
    () => t("This device can decode none of the codecs the host encodes.")],
  [/^The browser can decode none of the codecs of this computer\.$/,
    () => t("This device can decode none of the codecs the host encodes.")],
  [/^A resolution of (\d+)x(\d+) is not supported\.$/,
    (m) => t("A resolution of {width}x{height} is not supported.", { width: m[1], height: m[2] })],
  [/^A frame rate of (\d+) is not supported\.$/, (m) => t("A frame rate of {fps} is not supported.", { fps: m[1] })],
];

export function hostText(text) {
  for (const [pattern, say] of FIXED) {
    const match = pattern.exec(text);
    if (match) return say(match);
  }
  return text;
}
