// 共用的小元件：建立元素、圖示、卡片列、開關、展開鈕、提示。

type Child = Node | string | null | undefined | false;
type Props = Record<string, string | number | boolean | EventListener | undefined>;

/** 建立元素。`on*` 是事件，布林值是有無屬性，其餘是屬性。 */
export function h<K extends keyof HTMLElementTagNameMap>(
  tag: K,
  props: Props = {},
  ...children: Child[]
): HTMLElementTagNameMap[K] {
  const el = document.createElement(tag);
  for (const [name, value] of Object.entries(props)) {
    if (typeof value === "function") el.addEventListener(name.slice(2), value);
    else if (typeof value === "boolean") el.toggleAttribute(name, value);
    else if (value !== undefined) el.setAttribute(name, String(value));
  }
  el.append(...children.filter((c): c is Node | string => c !== null && c !== undefined && c !== false));
  return el;
}

/** Segoe Fluent Icons 的字元，或左上、右下斜放的兩個字。 */
export type Icon = number | readonly [string, string];

/** 圖示純裝飾，意思都另外寫成文字。 */
export const icon = (code: Icon) =>
  typeof code === "number"
    ? h("span", { class: "i", "aria-hidden": "true" }, String.fromCodePoint(code))
    : h("span", { class: "i pair", "aria-hidden": "true" }, ...code.map((c) => h("span", {}, c)));

export const button = (label: string, onclick: () => void, props: Props = {}, code?: number) =>
  h("button", { type: "button", class: "btn", ...props, onclick }, code !== undefined && icon(code), label);

/** 卡片列的內容：左邊圖示與兩行說明，右邊控制項。 */
export function head(code: Icon, title: Child, description: Child, ...end: Child[]): HTMLElement {
  return h(
    "div",
    { class: "head" },
    icon(code),
    h("div", { class: "tx" }, h("div", { class: "t1" }, title), description && h("div", { class: "t2" }, description)),
    end.length > 0 && h("div", { class: "end" }, ...end),
  );
}

/** 標題旁的灰色驚嘆號；滑鼠移上去、鍵盤焦點或點按時顯示 `text`，Esc 關閉。 */
export function tip(name: string, text: string, id: string): HTMLElement {
  const bubble = h("span", { class: "bubble", role: "tooltip", id, hidden: true }, text);
  const onKey = (e: KeyboardEvent) => {
    if (e.key === "Escape") hide();
  };
  const show = () => {
    bubble.hidden = false;
    document.addEventListener("keydown", onKey);
  };
  const hide = () => {
    bubble.hidden = true;
    document.removeEventListener("keydown", onKey);
  };
  const mark = h(
    "button",
    { type: "button", "aria-label": `${name}的注意事項`, "aria-describedby": id, onclick: show, onfocus: show, onblur: hide },
    icon(0xe783),
  );
  return h("span", { class: "tip", onpointerenter: show, onpointerleave: hide }, mark, bubble);
}

const onOff = (on: boolean) => (on ? "開" : "關");

export const toggle = (name: string, on: boolean, change: (on: boolean) => Promise<void>, key?: string): HTMLElement =>
  toggleWith(name, on, change, onOff, key).element;

/** 旁邊的字由 `state` 決定的開關，`null` 是不寫字；`show` 從外面改變它。 */
export function toggleWith(
  name: string,
  on: boolean,
  change: (on: boolean) => Promise<void>,
  state: ((on: boolean) => string) | null,
  key?: string,
) {
  const text = state && h("span", { "aria-hidden": "true" });
  const input = h("input", { type: "checkbox", role: "switch", "aria-label": name, "data-key": key });
  const show = (value: boolean) => {
    input.checked = value;
    if (text) text.textContent = state(value);
  };
  show(on);
  input.addEventListener("change", async () => {
    const wanted = input.checked;
    show(wanted);
    try {
      await change(wanted);
    } catch (e) {
      show(!wanted);
      toast(message(e));
    }
  });
  return { element: h("label", { class: "switch" }, text, input), show, input };
}

/** 展開或收合 `panel` 的按鈕。 */
export function expander(name: string, panel: HTMLElement, open: boolean, changed: (open: boolean) => void, key?: string) {
  const chevron = icon(0xe70d);
  const toggleButton = h(
    "button",
    { type: "button", class: "btn icon", "aria-label": `${name}的詳細資料`, "data-key": key },
    chevron,
  );
  const show = (value: boolean) => {
    panel.hidden = !value;
    toggleButton.setAttribute("aria-expanded", String(value));
    chevron.textContent = String.fromCodePoint(value ? 0xe70e : 0xe70d);
  };
  show(open);
  toggleButton.addEventListener("click", () => {
    const open = panel.hidden !== false;
    show(open);
    changed(open);
  });
  return toggleButton;
}

/** 失敗時的話：Rust 端回傳字串，或帶 `message` 的物件。 */
export function message(e: unknown): string {
  if (typeof e === "object" && e !== null && "message" in e) return String(e.message);
  return String(e);
}

let hideToast = 0;

/** 頁底的提示。帶動作的停久一點；滑鼠或焦點在上面時不消失。 */
export function toast(text: string, action?: { label: string; run: () => void }) {
  const host = document.getElementById("toast")!;
  const box = h("div", { class: "toast" }, h("span", {}, text));
  const close = () => {
    if (box.isConnected) box.remove();
  };
  if (action) {
    box.append(
      h("button", { type: "button", class: "link", onclick: () => { close(); action.run(); } }, action.label),
    );
  }
  const wait = () => {
    clearTimeout(hideToast);
    hideToast = window.setTimeout(() => {
      if (box.matches(":hover, :focus-within")) wait();
      else close();
    }, action ? 10_000 : 6_000);
  };
  // 對話框在最上層，提示要放進去才不會被遮住。
  const parent = document.querySelector("dialog[open]") ?? document.body;
  if (host.parentElement !== parent) parent.append(host);
  host.replaceChildren(box);
  wait();
}

/** 執行一個動作，失敗時用提示說明。 */
export async function attempt(run: () => Promise<void>) {
  try {
    await run();
  } catch (e) {
    toast(message(e));
  }
}

export const count = (n: number) => n.toLocaleString("zh-Hant-TW");
