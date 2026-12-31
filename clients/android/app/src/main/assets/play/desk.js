// What the stream page adds in a desktop browser: fullscreen, the keys a
// browser keeps for itself, and a first hint. The Android app is always
// fullscreen and gets every key.

import { t } from "./i18n.js";

/// Adds them to `player`, once its interface stands.
export function desk(player) {
  // Only in fullscreen, and only in Chromium: Esc, Alt+Tab and Ctrl+W reach the page.
  const lock = typeof navigator.keyboard?.lock === "function";
  const button = document.createElement("button");
  button.type = "button";
  button.className = "btn";
  button.dataset.act = "fullscreen";
  const note = document.createElement("span");
  note.className = "stream-note";
  player.bar.querySelector("[data-act=disconnect]").before(button);
  player.bar.append(note);

  const show = () => {
    const full = document.fullscreenElement === player.root;
    button.textContent = full ? t("Leave fullscreen") : t("Fullscreen");
    if (full) note.textContent = lock ? t("Hold Esc to leave fullscreen.") : t("Esc leaves fullscreen.");
    else if (lock) note.textContent = t("Esc, Alt+Tab and Ctrl+W go to the stream in fullscreen only.");
    else note.textContent = t("Esc, Alt+Tab and Ctrl+W stay with the browser.");
  };
  player.toggleFullscreen = () => {
    const done = document.fullscreenElement ? document.exitFullscreen() : player.root.requestFullscreen();
    done.catch(() => { /* Not allowed here, or not from a gesture. */ });
  };
  button.addEventListener("click", () => {
    player.toggleFullscreen();
    // Else Space and Enter press the button again.
    player.view.focus();
  });
  player.on(document, "fullscreenchange", () => {
    if (lock) {
      if (document.fullscreenElement) navigator.keyboard.lock().catch(() => {});
      else navigator.keyboard.unlock();
    }
    show();
  });
  show();

  // Ctrl+W or a closed window asks first while the stream runs.
  player.on(window, "beforeunload", (e) => e.preventDefault());

  // A tab starts without sound and with the mouse outside until a click.
  player.hint(t("Click the picture for sound and the mouse. Ctrl+Alt+Shift+Z frees the mouse, the top edge of the picture shows the bar."));
  player.on(player.view, "pointerdown", () => player.hint(""), { once: true });
}
