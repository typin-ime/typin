// 字形偏好：展開後一組字一列，左邊是例詞，右邊選要用哪個字（mockup `set-3g`）。

import { api, type GlyphPair } from "./api.js";
import type { Expandable } from "./catalog.js";
import { attempt, button, expander, h, message, toast } from "./ui.js";

/** 換頁再回來時照樣展開。 */
let expanded = false;

/** 按方向鍵會連續改好幾次；一次存一個，最後留下的才是最後選的。 */
let saving = Promise.resolve();

function row(pair: GlyphPair): HTMLElement {
  const [a, b] = pair.glyphs;
  const examples = h("span", { class: "eg" });
  const choices = [a, b, null].map((glyph) => {
    const input = h("input", { type: "radio", name: `glyph-${a}` });
    input.addEventListener("change", () => choose(glyph));
    return { glyph, input };
  });
  const show = (preferred: string | null) => {
    examples.textContent = pair.examples.replaceAll("{}", preferred ?? a);
    examples.classList.toggle("off", preferred === null);
    for (const { glyph, input } of choices) input.checked = glyph === preferred;
  };
  const choose = (glyph: string | null) => {
    show(glyph);
    saving = saving.then(async () => {
      try {
        await api.preferGlyph(pair.glyphs, glyph);
        pair.preferred = glyph;
      } catch (e) {
        show(pair.preferred);
        toast(message(e));
      }
    });
  };
  show(pair.preferred);
  return h(
    "li",
    {},
    examples,
    h(
      "div",
      { class: "segmented", role: "radiogroup", "aria-label": `${a}或${b}` },
      ...choices.map(({ glyph, input }) => h("label", {}, input, h("span", {}, glyph ?? "不統一"))),
    ),
  );
}

export function glyphsControl(): Expandable {
  const list = h("ul", { class: "glyphs", "aria-label": "字形偏好", hidden: true });
  const open = button("開啟檔案", () => attempt(() => api.open({ kind: "glyphs" })), {
    "aria-label": "開啟字形偏好的檔案",
  });
  void attempt(async () => {
    list.replaceChildren(...(await api.glyphPairs()).map(row));
    list.hidden = false;
  });
  const panel = h("div", { class: "panel" }, list, h("div", { class: "actions" }, open));
  const more = expander("字形偏好", panel, expanded, (open) => {
    expanded = open;
  });
  return { end: [more], panel };
}
