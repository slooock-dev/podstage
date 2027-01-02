// The text lines both Play and the Manage Sessions page draw from one session
// entry of GET state: the preview's placeholder, what runs next to it on the desktop, the games a lock
// refused or left without save sync, a LAN it could not join, the stream and its quality. Names from
// the host reach the page as text nodes only.

import { t } from "./i18n.mjs";

// The text in place of a preview frame the session has none of. The streamer
// starts Big Picture only when a client launches it: until then the stream
// is absent or idle and nothing is getting ready. A login session says that
// Steam gets ready throughout; a session without Steam, and the podstage
// surface, that they wait for the first client.
export function previewText(s) {
  if (!s) return "";
  if (s.preview === "off") return t("Preview is off");
  if (s.preview !== "waiting") return "";
  const steam = t("Steam is getting ready. The first start can take several minutes.");
  if (s.login) return steam;
  if (s.steam === false || s.surface === "podstage") {
    return t("Waiting for the first client. The session starts when it connects.");
  }
  const launched = s.stream && s.stream.state !== "idle";
  return launched ? steam : t("Big Picture starts when the first client connects.");
}

// What runs on the desktop next to the session.
export function desktopLines(s) {
  const lines = [];
  if (s && s.desktop_steam) {
    lines.push(t("Desktop Steam uses the same account: restart it after the session."));
  }
  for (const name of (s && s.desktop_games) || []) {
    lines.push(t("{name} also runs on the desktop. Quit one side.", { name }));
  }
  return lines;
}

// A holder the host cannot name reads as the unnamed sentence. A session
// whose lan is null was not to join a LAN, which is no fault.
export function noticeLines(s) {
  const lines = [];
  if (s && s.lan === false) {
    lines.push(t("LAN games do not find this session. The host's log names the cause."));
  }
  for (const g of (s && s.refused) || []) {
    lines.push(g.holder
      ? t("{name} not started: its prefix is in use by {holder}.", { name: g.name, holder: g.holder })
      : t("{game} is in use.", { game: g.name }));
  }
  for (const g of (s && s.saves_elsewhere) || []) {
    lines.push(g.holder
      ? t("{name} runs without save sync: its saves sync in {holder}.", { name: g.name, holder: g.holder })
      : t("Saves of {game} are not synced: they are in use.", { game: g.name }));
  }
  return lines;
}

function codecName(codec) {
  switch (codec) {
    case "h264": return "H.264";
    case "hevc": return "HEVC";
    case "av1": return "AV1";
    case "pyrowave": return "PyroWave";
    default: return codec;
  }
}

// The stream of the session as labelled values, "" for one it has none of.
export function streamValues(s) {
  const stream = s && s.stream;
  if (!stream) return { device: "", frameRate: "", codec: "" };
  if (stream.state === "idle") return { device: t("No device is streaming."), frameRate: "", codec: "" };
  const state = stream.state === "grace" ? t("disconnected, waiting")
    : stream.state === "starting" ? t("starting") : "";
  const device = stream.device || t("Unnamed device");
  return {
    device: state ? `${device}, ${state}` : device,
    frameRate: stream.mode ? t("{fps} fps", { fps: stream.mode.fps }) : "",
    codec: stream.codec ? codecName(stream.codec) : "",
  };
}

// The device beside the one that plays, "" without one.
export function besideLine(s) {
  const guest = s && s.stream && s.stream.beside;
  if (!guest) return "";
  const name = guest.device || t("Unnamed device");
  return guest.sends === "pads" ? t("{name} plays along", { name }) : t("{name} watches", { name });
}

// The streamer's figures of the last second, "" without any. A null loss
// is one the client does not report (the browser stream): not measured,
// which is not 0 %.
export function qualityValues(q) {
  if (!q) return { fps: "", bitrate: "", encode: "", roundTrip: "", loss: "" };
  return {
    fps: t("{fps} fps", { fps: Math.round(q.fps) }),
    bitrate: `${(q.bitrate_kbps / 1000).toFixed(1)} Mbit/s`,
    encode: `${q.encode_ms.toFixed(1)} ms`,
    roundTrip: q.round_trip_ms !== null ? `${Math.round(q.round_trip_ms)} ms` : "",
    loss: q.loss_percent !== null ? `${q.loss_percent.toFixed(1)} %` : t("not measured"),
  };
}

// Mouse and keyboard as a value, "" while they pass and will pass. Now is
// the session's own value, which its streamer read at the start, else the
// host's; the next start takes the host's setting.
export function inputValues(state, s) {
  const next = !(state && state.host && state.host.mouse_keyboard === false);
  const now = s && typeof s.mouse_keyboard === "boolean" ? s.mouse_keyboard : next;
  if (now === next) return { mouseKeyboard: now ? "" : t("off") };
  return { mouseKeyboard: now ? t("on until the session restarts") : t("off until the session restarts") };
}

export function qualityHint(q) {
  switch (q && q.hint) {
    case "host": return t("The host encodes slower than the frames come. Lower the resolution or the frame rate.");
    default: return "";
  }
}
