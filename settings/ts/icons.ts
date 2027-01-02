// 「自訂」頁的工作列圖示：中文、英文和輸入法各選各的（mockup custom-1i、1j，D52）。

import { api, type Icons, type IconState } from "./api.js";
import { iconRow } from "./catalog.js";
import { grid, saving, shadeSwitch, thumbnail, tile } from "./previews.js";
import { attempt, button, h, head, icon, message, toast } from "./ui.js";

type Slot = keyof Icons;

interface State {
  icons: Icons;
  /** 匯入過的圖片。 */
  pictures: string[];
}

const plain: Icons = { chinese: "chinese", english: "english", ime: "zhuyin" };

export const slots: { id: Slot; name: string; note: string }[] = [
  { id: "chinese", name: "中文", note: "打中文時顯示" },
  { id: "english", name: "英文", note: "切到英文時顯示，密碼欄固定顯示「英」和鎖頭" },
  { id: "ime", name: "輸入法", note: "Typin 本身的圖示" },
];

/** 名稱和 Rust 端的 `Icon` 相同。 */
const builtIn: [id: string, name: string][] = [
  ["chinese", "中"],
  ["english", "英"],
  ["zhuyin", "ㄅ"],
  ["tone-face", "聲調臉"],
  ["dog", "狗狗"],
  ["sleepy-dog", "想睡的狗狗"],
  ["cat", "貓"],
  ["sleeping-cat", "睡著的貓"],
  ["boba", "珍奶"],
  ["empty-boba", "喝完了"],
];
/** 成對的圖示：［中文, 英文］。 */
const pairs = [
  ["dog", "sleepy-dog"],
  ["cat", "sleeping-cat"],
  ["boba", "empty-boba"],
] as const;

/** 選了成對的一張，另一個模式還是預設的字才一起換，自己選過的不動。 */
function pick(icons: Icons, slot: Slot, id: string): Icons {
  const next = { ...icons, [slot]: id };
  const pair = pairs.find((pair) => pair.some((one) => one === id));
  if (slot === "chinese" && pair?.[0] === id && icons.english === plain.english) next.english = pair[1];
  if (slot === "english" && pair?.[1] === id && icons.chinese === plain.chinese) next.chinese = pair[0];
  return next;
}

/** 在 `canvas` 畫邊長 `size`（CSS 像素）的圖示。 */
export const drawIcon = (canvas: HTMLCanvasElement, id: string, size: number, dark: boolean) => {
  const pixels = Math.round(size * devicePixelRatio);
  return thumbnail(canvas, ["icon", id, pixels, dark], () => api.renderIcon(id, pixels, dark));
};

/** `back` 是標題左邊的返回鈕。 */
export async function iconsPage(content: HTMLElement, back: HTMLElement) {
  draw(content, back, await api.icons());
}

function draw(content: HTMLElement, back: HTMLElement, start: IconState) {
  let now: State = { icons: start.icons, pictures: start.pictures };
  let saved = now;
  const history: State[] = [];
  let slot: Slot = "chinese";
  let dark = start.dark;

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
    redraw();
  };

  const undo = button("復原", () => {
    const last = history.pop();
    if (!last) return;
    now = last;
    save();
    redraw();
  }, {}, 0xe7a7);
  const reset = button("恢復預設", () => change({ icons: plain }));

  const add = () =>
    attempt(async () => {
      const picture = await api.chooseIcon(now.pictures);
      if (!picture || !section.isConnected) return;
      const other = slots.find(({ id }) => id !== slot && id !== "ime" && slot !== "ime" && now.icons[id] === picture);
      if (other) return toast(`這張圖片${other.name}正在使用，請換一張，才分得出目前的模式`);
      const pictures = now.pictures.includes(picture) ? now.pictures : [...now.pictures, picture];
      if (now.icons[slot] !== picture) change({ icons: { ...now.icons, [slot]: picture }, pictures });
    });
  const remove = (picture: string) => {
    const icons = { ...now.icons };
    for (const { id } of slots) if (icons[id] === picture) icons[id] = plain[id];
    // 另一個模式剛好用著這個模式的預設字。
    if (icons.chinese === icons.english) Object.assign(icons, { chinese: plain.chinese, english: plain.english });
    change({ icons, pictures: now.pictures.filter((one) => one !== picture) });
  };

  const small = (id: string, size: number) => {
    const canvas = h("canvas");
    void drawIcon(canvas, id, size, dark);
    return canvas;
  };
  const slotButton = ({ id, name }: (typeof slots)[number]) =>
    h(
      "button",
      {
        type: "button",
        "aria-pressed": String(id === slot),
        "data-key": `slot-${id}`,
        onclick: () => {
          slot = id;
          redraw();
        },
      },
      h("span", { class: "see", "aria-hidden": "true" }, small(now.icons[id], 52), small(now.icons[id], 16)),
      h("span", {}, name),
    );

  const choices = () => {
    const chosen = now.icons[slot];
    const other = slots.find(({ id }) => slot !== "ime" && id !== "ime" && id !== slot);
    const mine = now.pictures.map((id, i): [string, string] => [id, i ? `我的圖 ${i + 1}` : "我的圖"]);
    const option = ([id, name]: [string, string]) => {
      const taken = other && now.icons[other.id] === id;
      const element = tile(id, id === chosen, taken ? `${other.name}使用中` : name, small(id, 36), () => {
        if (id !== now.icons[slot]) change({ icons: pick(now.icons, slot, id) });
      });
      if (taken) {
        element.disabled = true;
        element.setAttribute("aria-label", `${name}，${other.name}使用中`);
      }
      return element;
    };
    const more = tile("add", false, "匯入圖片", icon(0xe710), () => void add());
    // 這一格是動作，不是選項。
    more.removeAttribute("aria-pressed");
    more.classList.add("add");
    return [
      grid(`${slots.find(({ id }) => id === slot)!.name}圖示`, "icons", ...[...builtIn, ...mine].map(option), more),
      now.pictures.includes(chosen) &&
        h(
          "div",
          { class: "card" },
          head(0xe8b9, "我的圖", "圖片只留在這台電腦", button("移除", () => remove(chosen), { "data-key": "remove" })),
        ),
    ].filter((element) => element !== false);
  };

  const shade = shadeSwitch((value) => {
    dark = value;
    redraw();
  });
  const slotRow = h("div", { class: "slots", id: `row-${iconRow.id}`, role: "group", "aria-label": "要改哪個圖示" });
  const title = h("h2");
  const note = h("span", { class: "t2" });
  const panel = h("div", { class: "options" });
  const section = h(
    "section",
    { class: "customize icons" },
    h("div", { class: "title" }, back, h("h1", {}, "工作列圖示"), undo, reset),
    slotRow,
    h("div", { class: "picking" }, title, note, shade.element),
    panel,
  );

  function redraw() {
    const active = document.activeElement;
    const focused = section.contains(active) && active?.getAttribute("data-key");
    const wasUndo = active === undo || active === reset;
    section.classList.toggle("dark", dark);
    shade.show(dark);
    const { name, note: text } = slots.find(({ id }) => id === slot)!;
    title.textContent = `${name}圖示`;
    note.textContent = text;
    slotRow.replaceChildren(...slots.map(slotButton));
    panel.replaceChildren(...choices());
    undo.disabled = history.length === 0;
    reset.disabled = JSON.stringify(now.icons) === JSON.stringify(plain);
    const find = (key: string) => section.querySelector<HTMLElement>(`[data-key="${CSS.escape(key)}"]`);
    // 動作後同一個按鈕還在，焦點就留在上面；移除圖片後那一列不見了，改到現在選的圖示。
    if (focused) (find(focused) ?? find(now.icons[slot]))?.focus({ preventScroll: true });
    if (wasUndo && document.activeElement !== active) ([undo, reset].find((b) => !b.disabled) ?? back).focus();
  }

  redraw();
  content.replaceChildren(section);
}
