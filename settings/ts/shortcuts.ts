// 快捷鍵（mockup `set-3j`）：每個功能從幾個不會互相撞到的鍵裡選一個。

import { api, type Options, type ShortcutName } from "./api.js";
import type { Expandable } from "./catalog.js";
import { attempt, expander, h } from "./ui.js";

/** 文字裡的 `{symbols}` 換成目前的鍵，例如「`」或「Ctrl＋Alt＋E」。 */
export const withKeys = (text: string, { shortcuts }: Options) =>
  text.replace(/\{(\w+)\}/g, (_, name: ShortcutName) => shortcuts[name].keys.join("＋"));

/** 快捷鍵改了；頁面上提到它的文字要跟著換。 */
export const changedEvent = "shortcuts-changed";

const caps = (keys: string[]) => keys.map((key) => h("kbd", {}, key));

/** 單獨一個「`」太小，看不出是哪個鍵，所以加上位置。 */
const keyText = (keys: string[]) => (keys.join() === "`" ? "`（1 的左邊）" : keys.join(" + "));

/** `after` 接在按鍵後面，例如新增自訂詞的字數。 */
export function shortcutControl(options: Options, name: ShortcutName, title: string, after = ""): HTMLElement {
  const { choices } = options.shortcuts[name];
  const select = h(
    "select",
    { class: "shortcut", "aria-label": `${title}的快捷鍵` },
    h("button", {}, document.createElement("selectedcontent")),
    // 第一個是預設；標示只在打開的選單裡出現。
    ...choices.map(({ value, keys }, i) =>
      h("option", { value }, keyText(keys) + after, ...(i ? [] : [h("small", {}, " 預設")])),
    ),
  );
  select.value = options.shortcuts[name].value;
  select.addEventListener("change", () =>
    attempt(async () => {
      try {
        options.shortcuts = await api.setShortcut(name, select.value);
        select.dispatchEvent(new Event(changedEvent, { bubbles: true }));
      } finally {
        select.value = options.shortcuts[name].value;
      }
    }),
  );
  return select;
}

/** 不能改的按鍵。Enter、Esc 和數字鍵和其他輸入法一樣，不列。 */
const fixedKeys: { does: string; keys: string[] }[] = [
  { does: "切換中英文", keys: ["Shift"] },
  { does: "切換全形、半形英數", keys: ["Shift", "空白鍵"] },
  { does: "打開候選窗", keys: ["↓"] },
  { does: "整句換另一種選字", keys: ["Tab"] },
  { does: "選取正在打的整段字", keys: ["Ctrl", "A"] },
];

/** 換頁再回來時照樣展開。 */
let expanded = false;

export function fixedKeysControl(title: string): Expandable {
  const rows = fixedKeys.map(({ does, keys }) =>
    h("li", {}, h("span", {}, does), h("span", { class: "caps" }, ...caps(keys))),
  );
  const panel = h("div", { class: "panel" }, h("ul", { class: "fixed-keys", "aria-label": title }, ...rows));
  const more = expander(title, panel, expanded, (open) => {
    expanded = open;
  });
  return { end: [more], panel };
}
