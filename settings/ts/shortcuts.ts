// 自訂快捷鍵（mockup `set-3j`）：按鈕顯示目前的鍵，點了直接按新的鍵；可以用就立刻儲存。

import { api, type Options, type ShortcutName } from "./api.js";
import type { Expandable } from "./catalog.js";
import { attempt, button, h, message } from "./ui.js";

/** 文字裡的 `{symbols}` 換成目前的鍵，例如「`」或「Ctrl＋Alt＋E」。 */
export const withKeys = (text: string, { shortcuts }: Options) =>
  text.replace(/\{(\w+)\}/g, (_, name: ShortcutName) => shortcuts[name].keys.join("＋"));

/** 快捷鍵改了；頁面上提到它的文字要跟著換。 */
export const changedEvent = "shortcuts-changed";

/** 實體鍵位的名稱換成登錄值的寫法。薄殼也照美式鍵盤的鍵位認鍵。 */
const names: Record<string, string> = {
  Escape: "esc",
  ArrowLeft: "left",
  ArrowRight: "right",
  ArrowUp: "up",
  ArrowDown: "down",
  Semicolon: ";",
  Equal: "=",
  Comma: ",",
  Minus: "-",
  Period: ".",
  Slash: "/",
  Backquote: "`",
  BracketLeft: "[",
  Backslash: "\\",
  BracketRight: "]",
  Quote: "'",
};

function pressed(e: KeyboardEvent): string {
  const key = names[e.code] ?? e.code.replace(/^(Key|Digit)(?=.$)/, "").toLowerCase();
  const held = [e.metaKey && "win", e.ctrlKey && "ctrl", e.altKey && "alt", e.shiftKey && "shift"];
  return [...held.filter(Boolean), key].join("+");
}

const isModifier = (e: KeyboardEvent) => /^(Control|Shift|Alt|Meta)(Left|Right)$/.test(e.code);

const caps = (keys: string[]) => keys.map((key) => h("kbd", {}, key));

/** 每一種控制項都有的部分：還原鈕、不能用的原因，以及存檔。 */
function shell(options: Options, name: ShortcutName, title: string, show: () => void) {
  const problem = h("p", { class: "error", role: "alert" });
  const restore = button(
    "",
    () =>
      attempt(async () => {
        await save(null);
        control().focus();
      }),
    { class: "btn icon restore", "aria-label": `${title}：還原預設的快捷鍵`, title: "還原預設" },
    0xe7a7,
  );
  const control = () => restore.parentElement!.querySelector<HTMLElement>(":is(select, .keys)")!;
  const render = () => {
    restore.hidden = !options.shortcuts[name].changed;
    show();
  };
  const save = async (key: string | null) => {
    options.shortcuts = await api.setShortcut(name, key);
    problem.textContent = "";
    render();
    problem.dispatchEvent(new Event(changedEvent, { bubbles: true }));
  };
  return { problem, restore, render, save };
}

export function shortcutControl(options: Options, name: ShortcutName, title: string): Expandable {
  let recording = false;
  const keys = h("button", { type: "button", class: "btn keys" });
  const { problem, restore, render, save } = shell(options, name, title, () => {
    const current = options.shortcuts[name].keys;
    keys.classList.toggle("recording", recording);
    keys.replaceChildren(...(recording ? ["按下新的按鍵…"] : caps(current)));
    keys.setAttribute(
      "aria-label",
      recording ? `${title}：按下新的按鍵，Esc 取消` : `${title}的快捷鍵：${current.join("＋")}，按一下更改`,
    );
  });
  const record = (on: boolean) => {
    recording = on;
    problem.textContent = "";
    render();
  };
  keys.addEventListener("click", () => record(!recording));
  keys.addEventListener("blur", () => recording && record(false));
  keys.addEventListener("keydown", async (e) => {
    if (!recording) return;
    const key = pressed(e);
    // Tab 照樣離開這個按鈕，不把只用鍵盤的人困住。
    if (key === "tab" || key === "shift+tab") return;
    e.preventDefault();
    e.stopPropagation();
    if (key === "esc") return record(false);
    if (e.repeat || isModifier(e)) return;
    try {
      recording = false;
      await save(key);
    } catch (why) {
      // 維持原本的鍵，等下一個；這時已經點到別處就算取消。
      recording = document.activeElement === keys;
      render();
      problem.textContent = recording ? message(why) : "";
    }
  });
  render();
  return { end: [restore, keys], panel: problem };
}

/** 新增自訂詞的數字是字數，所以只選前面的修飾鍵。 */
const addPhraseChoices: { value: string; keys: string[] }[] = [
  { value: "ctrl", keys: ["Ctrl"] },
  { value: "ctrl+shift", keys: ["Ctrl", "Shift"] },
  { value: "alt", keys: ["Alt"] },
];

export function addPhraseControl(options: Options, title: string): Expandable {
  const select = h(
    "select",
    { "aria-label": `${title}的快捷鍵` },
    h("button", {}, document.createElement("selectedcontent")),
    ...addPhraseChoices.map(({ value, keys }) => h("option", { value }, h("span", {}, ...caps(keys), " 加 2–9"))),
  );
  const { problem, restore, render, save } = shell(options, "addPhrase", title, () => {
    select.value = options.shortcuts.addPhrase.value;
  });
  select.addEventListener("change", async () => {
    try {
      await save(select.value);
    } catch (why) {
      render();
      problem.textContent = message(why);
    }
  });
  render();
  return { end: [restore, select], panel: problem };
}
