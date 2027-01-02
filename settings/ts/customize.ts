// 「自訂」頁的第一層：候選窗和工作列圖示各一張大卡片，直接顯示現在的樣子（mockup custom-1a，D50）。

import { api } from "./api.js";
import { candidatePage } from "./candidate.js";
import { iconRow, lookRows } from "./catalog.js";
import { drawIcon, iconsPage, slots } from "./icons.js";
import { paint, saving, unpack } from "./previews.js";
import { attempt, h, icon } from "./ui.js";

type View = "candidate" | "icons";

/** `row` 是搜尋選到的項目，直接到那一類。 */
export function customizePage(content: HTMLElement, row?: string) {
  if (row === iconRow.id) return open(content, "icons");
  if (Object.values(lookRows).some(({ id }) => id === row)) return open(content, "candidate", row);
  return home(content);
}

async function open(content: HTMLElement, view: View, row?: string) {
  const back = h(
    "button",
    { type: "button", class: "btn icon back", "aria-label": "返回自訂", onclick: () => void attempt(() => home(content, view)) },
    icon(0xe72b),
  );
  if (view === "icons") await iconsPage(content, back);
  else await candidatePage(content, back, row);
  content.scrollTop = 0;
  back.focus();
}

/** `from` 是剛剛離開的那一類，焦點回到它的卡片。 */
async function home(content: HTMLElement, from?: View) {
  await saving.done;
  const [look, options, icons] = await Promise.all([api.look(), api.options(), api.icons()]);
  const card = (view: View, name: string, dark: boolean, ...picture: Node[]) => {
    const see = h("span", { class: dark ? "see dark" : "see", "aria-hidden": "true" }, ...picture);
    const element = h(
      "button",
      { type: "button", class: `entry ${view}`, onclick: () => void attempt(() => open(content, view)) },
      see,
      h("span", { class: "cap" }, name, icon(0xe76c)),
    );
    return { element, see };
  };
  const window = h("canvas");
  const candidate = card("candidate", "候選窗", look.dark, window);
  const pictures = slots.map(({ id }) => ({ id, canvas: h("canvas") }));
  const taskbar = card("icons", "工作列圖示", icons.dark, ...pictures.map(({ canvas }) => canvas));
  content.replaceChildren(h("section", { class: "customize" }, h("h1", {}, "自訂"), candidate.element, taskbar.element));
  content.scrollTop = 0;
  if (from) (from === "icons" ? taskbar : candidate).element.focus();

  const draw = () => {
    const dpr = devicePixelRatio;
    const { clientWidth: width, clientHeight: height } = candidate.see;
    const vertical = options.candidateLayout === "vertical";
    const max: [number, number] = [Math.max(width - 48, 40) * dpr, Math.max(height - 32, 40) * dpr];
    void attempt(async () => {
      const showing = { look: look.look, vertical, dark: look.dark, count: 10, scale: dpr, max };
      paint(window, unpack(await api.renderLook(showing)));
    });
    for (const { id, canvas } of pictures) void drawIcon(canvas, icons.icons[id], 52, icons.dark);
  };
  // 放進頁面時也會通知一次，第一次就在這裡畫。
  new ResizeObserver(draw).observe(candidate.see);
}
