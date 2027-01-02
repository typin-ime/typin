// 「自訂」頁的工作列圖示：輸入法、中文和英文各一列，展開就能選（mockup icons-1a、1b，D52）。

import { api, type Icons, type IconState } from "./api.js";
import { iconRow } from "./catalog.js";
import { saving, thumbnail } from "./previews.js";
import { attempt, button, h, icon, message, toast } from "./ui.js";

type Slot = keyof Icons;
type Motion = "open" | "pick";

interface State {
  icons: Icons;
  /** 匯入過的圖片。 */
  pictures: string[];
}

const plain: Icons = { chinese: "chinese", english: "english", ime: "zhuyin" };

const slots: { id: Slot; name: string; note: string }[] = [
  { id: "ime", name: "輸入法", note: "Typin 本身的圖示" },
  { id: "chinese", name: "中文", note: "打中文時顯示" },
  { id: "english", name: "英文", note: "切到英文時顯示，密碼欄固定顯示「英」和鎖頭" },
];

/** 名稱和 Rust 端的 `Icon` 相同。 */
const builtIn: [id: string, name: string][] = [
  ["chinese", "中"],
  ["english", "英"],
  ["zhuyin", "注音符號"],
  ["tone-face", "聲調臉"],
];

/** 換掉一個圖示。中文和英文不能一樣，選到另一個正在用的就對調。 */
function pick(icons: Icons, slot: Slot, id: string): Icons {
  const other = slot === "chinese" ? "english" : "chinese";
  const swap = slot !== "ime" && icons[other] === id;
  return { ...icons, ...(swap && { [other]: icons[slot] }), [slot]: id };
}

/** 邊長 `size`（CSS 像素）的圖示，`dark` 是底色。 */
function picture(id: string, size: number, dark: boolean) {
  const canvas = h("canvas", { "aria-hidden": "true" });
  const pixels = Math.round(size * devicePixelRatio);
  void thumbnail(canvas, ["icon", id, pixels, dark], () => api.renderIcon(id, pixels, dark));
  return canvas;
}

/** 工作列右邊的樣子，圖示是實際大小。`mode` 是現在的中文或英文圖示，可以換成按鈕。 */
export function taskbar(icons: Icons, dark: boolean, mode: HTMLElement = h("span", {}, picture(icons.chinese, 16, dark))) {
  const now = new Date();
  const time = now.toLocaleTimeString("zh-TW", { hour: "2-digit", minute: "2-digit" }).replace(/^\D+/, "$& ");
  const clock = h("span", { class: "clock", "aria-hidden": "true" }, time, h("br"), now.toLocaleDateString("zh-TW"));
  const system = [0xe701, 0xe767].map(icon);
  return h("div", { class: dark ? "taskbar dark" : "taskbar" }, icon(0xe70e), mode, h("span", {}, picture(icons.ime, 16, dark)), ...system, clock);
}

/** 預覽在工作列按一下就換成另一個模式的按鈕。 */
function modeButton(icons: Icons, english: boolean, dark: boolean, onclick: () => void) {
  const name = `預覽：現在是${english ? "英文" : "中文"}，按一下切換`;
  const props = { type: "button", title: "預覽中文和英文", "aria-label": name, "data-key": "mode", onclick };
  return h("button", props, picture(english ? icons.english : icons.chinese, 16, dark));
}

/** `back` 是標題左邊的返回鈕。 */
export async function iconsPage(content: HTMLElement, back: HTMLElement) {
  draw(content, back, await api.icons());
}

function draw(content: HTMLElement, back: HTMLElement, start: IconState) {
  let now: State = { icons: start.icons, pictures: start.pictures };
  let saved = now;
  const history: State[] = [];
  let open: Slot | undefined = "ime";
  let english = false;
  const night = matchMedia("(prefers-color-scheme: dark)");

  const save = () => {
    const wanted = now;
    saving.done = saving.done.then(async () => {
      // 後面還有更新的就只存最後那個。
      if (wanted !== now) return;
      try {
        const shown = await api.setIcons(wanted.icons, wanted.pictures);
        const other = wanted.icons.ime !== saved.icons.ime;
        saved = wanted;
        // 中文和英文的圖示回到打字的程式就會換，不必特別說。
        if (!shown && other) toast("已變更。切換到別的輸入法再切回來，就會看到新圖示");
      } catch (e) {
        toast(message(e));
        if (wanted !== now) return;
        now = saved;
        if (history.at(-1) === saved) history.pop();
        redraw();
      }
    });
  };
  const change = (next: Partial<State>) => {
    history.push(now);
    now = { ...now, ...next };
    save();
    redraw("pick");
  };

  const undo = button("復原", () => {
    const last = history.pop();
    if (!last) return;
    now = last;
    save();
    redraw();
  }, {}, 0xe7a7);
  const reset = button("恢復預設", () => change({ icons: plain }));

  const choose = (slot: Slot, id: string, pictures = now.pictures) => {
    if (id === now.icons[slot]) return;
    const icons = pick(now.icons, slot, id);
    const swapped = slot !== "ime" && icons.chinese !== now.icons.chinese && icons.english !== now.icons.english;
    if (slot !== "ime") english = slot === "english";
    change({ icons, pictures });
    if (swapped) toast("中文和英文的圖示已對調");
  };
  const add = (slot: Slot) =>
    attempt(async () => {
      const id = await api.chooseIcon(now.pictures);
      if (!id || !section.isConnected) return;
      choose(slot, id, now.pictures.includes(id) ? now.pictures : [...now.pictures, id]);
    });
  const remove = (id: string) => {
    const icons = { ...now.icons };
    for (const slot of slots) if (icons[slot.id] === id) icons[slot.id] = plain[slot.id];
    // 另一個模式剛好用著這個模式的預設字。
    if (icons.chinese === icons.english) Object.assign(icons, { chinese: plain.chinese, english: plain.english });
    change({ icons, pictures: now.pictures.filter((one) => one !== id) });
  };

  const choices = (slot: Slot, name: string) => {
    const option = (id: string, label: string) => {
      const props = { type: "button", title: label, "aria-label": label, "aria-pressed": String(id === now.icons[slot]), "data-key": id };
      return h("button", { ...props, onclick: () => choose(slot, id) }, picture(id, 20, night.matches));
    };
    const mine = now.pictures.map((id, i) => {
      const label = i ? `我的圖 ${i + 1}` : "我的圖";
      const props = { type: "button", class: "remove", title: "刪除這張圖", "aria-label": `刪除${label}`, onclick: () => remove(id) };
      return h("span", { class: "mine" }, option(id, label), h("button", props, icon(0xe711)));
    });
    const more = { type: "button", class: "add", title: "匯入圖片，只留在這台電腦", "aria-label": "匯入圖片", "data-key": "add" };
    return h(
      "div",
      { class: "choices", id: `choices-${slot}`, role: "group", "aria-label": `${name}圖示` },
      ...builtIn.map(([id, label]) => option(id, label)),
      ...mine,
      h("button", { ...more, onclick: () => void add(slot) }, icon(0xe710)),
    );
  };
  const row = ({ id, name, note }: (typeof slots)[number]) => {
    const expanded = id === open;
    const props = { type: "button", class: "pick", "aria-expanded": String(expanded), "data-key": `slot-${id}` };
    const toggle = () => {
      open = expanded ? undefined : id;
      if (id !== "ime") english = id === "english";
      redraw("open");
    };
    const text = h("span", { class: "tx" }, h("span", { class: "t1" }, name), h("span", { class: "t2" }, note));
    const controls = expanded ? `choices-${id}` : undefined;
    return h(
      "li",
      {},
      h("button", { ...props, "aria-controls": controls, onclick: toggle }, text, picture(now.icons[id], 20, night.matches), icon(0xe70d)),
      expanded && choices(id, name),
    );
  };

  const preview = h("div");
  const list = h("ul", { class: "card", id: `row-${iconRow.id}` });
  const title = h("div", { class: "title" }, back, h("h1", {}, "工作列圖示"), undo, reset);
  const section = h("section", { class: "customize icons" }, title, preview, list);

  /** `motion` 是剛剛做了什麼，只有那時才播動畫。 */
  function redraw(motion?: Motion) {
    const active = document.activeElement;
    const focused = section.contains(active) && active?.getAttribute("data-key");
    const inList = list.contains(active);
    const wasUndo = active === undo || active === reset;
    section.dataset.motion = motion ?? "";
    const flip = () => {
      english = !english;
      redraw();
    };
    preview.replaceChildren(taskbar(now.icons, start.dark, modeButton(now.icons, english, start.dark, flip)));
    list.replaceChildren(...slots.map(row));
    undo.disabled = history.length === 0;
    reset.disabled = JSON.stringify(now.icons) === JSON.stringify(plain);
    const find = (key: string) => section.querySelector<HTMLElement>(`[data-key="${CSS.escape(key)}"]`);
    // 動作後同一個按鈕還在，焦點就留在上面；刪除圖片後那一格不見了，改到現在選的圖示。
    if (focused) find(focused)?.focus({ preventScroll: true });
    else if (inList && open) find(now.icons[open])?.focus({ preventScroll: true });
    if (wasUndo && document.activeElement !== active) ([undo, reset].find((b) => !b.disabled) ?? back).focus();
  }

  // 視窗換成深色時，線條的圖示要換顏色；離開這一頁就不再聽。
  const shade = () => (section.isConnected ? redraw() : night.removeEventListener("change", shade));
  night.addEventListener("change", shade);
  redraw();
  content.replaceChildren(section);
}
