// The artwork block of the game editor: per slot the stored or staged
// picture, Upload, Pick and Clear. An upload is staged by the host and
// stored by Save; closing without Save drops the staged files (discard).

import { api } from "../api.mjs";
import { el } from "../dom.mjs";
import { t } from "../i18n.mjs";
import { pickPath } from "./filepicker.mjs";
import {
  artUrl, button, dirOf, enc, fieldErrors, IMAGES, imageType, sizeText, slotLabel, SLOTS,
  UPLOAD_MAX,
} from "./util.mjs";

// art: the editor's map, changed in place. start: the folder Pick opens
// without a picture. errors: where a refusal is said.
export function createArt({ g, isNew, art, start, errors }) {
  const rows = el("div", { class: "m-panel" });
  const input = el("input", { type: "file", accept: "image/png,image/jpeg", hidden: true });
  let slotToUpload = "";
  // Slots holding an upload. uploaded: an upload happened in this editor, so
  // closing without Save has staged files to drop even when Clear or Pick
  // took the slot back.
  const staged = new Set();
  let uploaded = false;

  input.addEventListener("change", async () => {
    const file = input.files && input.files[0];
    input.value = "";
    if (!file || !slotToUpload) return;
    if (file.size > UPLOAD_MAX) {
      errors.replaceChildren(el("p", {}, t("This picture is larger than {size}.",
        { size: sizeText(UPLOAD_MAX) })));
      return;
    }
    try {
      const type = await imageType(file);
      if (!type) {
        errors.replaceChildren(el("p", {}, t("This file is no PNG or JPEG picture.")));
        return;
      }
      const res = await api.upload(`games/${enc(g.id)}/art/${slotToUpload}`, file, type);
      art[slotToUpload] = res.path;
      staged.add(slotToUpload);
      uploaded = true;
      render();
    } catch (err) {
      errors.replaceChildren(...fieldErrors(err).map((msg) => el("p", {}, msg)));
    }
  });

  function render() {
    rows.replaceChildren(...SLOTS.map((slot) => {
      const path = art[slot] || "";
      const served = !isNew && path === (g.art[slot] || "") && g.art_slots.includes(slot);
      const upload = button(t("Upload …"), "", () => {
        slotToUpload = slot;
        input.click();
      }, { "data-action": "games.art_upload" });
      upload.disabled = isNew;
      upload.title = isNew ? t("Save the game first") : t("Up to {size}", { size: sizeText(UPLOAD_MAX) });
      const pick = button(t("Pick …"), "", async () => {
        const chosen = await pickPath({ title: slotLabel(slot), kind: "file", accept: IMAGES,
          start: dirOf(path || start()) });
        if (chosen) {
          art[slot] = chosen;
          staged.delete(slot);
          render();
        }
      }, { "data-action": "games.art_pick" });
      const clearArt = button(t("Clear"), "", () => {
        delete art[slot];
        staged.delete(slot);
        render();
      }, { "data-action": "games.art_clear" });
      clearArt.disabled = !path;
      return el("div", { class: "m-art-row" },
        el("span", { class: "m-caption" }, slotLabel(slot)),
        served ? el("img", { class: "m-art-thumb", alt: "", src: artUrl(g, slot) })
          : el("span", { class: "m-art-thumb" }),
        staged.has(slot)
          ? el("span", { class: "muted m-ellipsis", title: path }, t("Uploaded, stored with Save"))
          : el("span", { class: "mono m-ellipsis", title: path }, path || t("none")),
        upload, pick, clearArt);
    }));
  }

  return {
    node: el("div", { class: "m-panel" }, rows, input),
    render,
    discard() {
      if (uploaded) api.del(`games/${enc(g.id)}/art`).catch(() => {});
    },
  };
}
