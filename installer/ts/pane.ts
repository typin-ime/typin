// 右邊的內容：安裝與移除的視窗用同一種畫面、按鈕與進度。

import { api, type Progress } from "./api.js";
import { h } from "./ui.js";

const pane = document.getElementById("pane")!;

export interface Button {
  label: string;
  run: () => void;
}
export interface Screen {
  title: string;
  body: (Node | false)[];
  /** 沒有要選或要填的東西：放在正中間。 */
  short?: boolean;
  /** 第幾步（0 起算）與總共幾步；不在流程裡的畫面沒有。 */
  step?: [number, number];
  main?: Button;
  /** 只有按到主要按鈕才算，焦點在標題時按 Enter 不算。 */
  careful?: boolean;
  other?: Button;
}

const button = ({ label, run }: Button, kind = "") => h("button", { type: "button", class: `b ${kind}`, onclick: run }, label);
export const paragraph = (text: string) => h("p", { class: "big" }, text);

/** 換畫面，回傳主要按鈕。焦點放在標題，報讀軟體會讀出來；這時按 Enter 等於按主要按鈕。 */
export function show({ title, body, short = false, step, main, careful = false, other }: Screen): HTMLButtonElement | undefined {
  const dots =
    step !== undefined &&
    h(
      "div",
      { class: "dots", id: "dots", role: "img", "aria-label": `第 ${step[0] + 1} 步，共 ${step[1]} 步` },
      ...Array.from({ length: step[1] }, (_, i) => h("i", { class: i === step[0] ? "on" : "" })),
    );
  const next = main && button(main, "p");
  const heading = h("h1", { tabindex: -1, ...(dots && { "aria-describedby": "dots" }) }, title);
  heading.addEventListener("keydown", (e) => {
    if (e.key === "Enter" && !careful) next?.click();
  });
  pane.classList.toggle("short", short);
  pane.replaceChildren(
    h("div", { class: "in" }, heading, h("div", { class: "body" }, ...body.filter((node) => node !== false))),
    // 有步驟時「上一步」在左、圓點在中間、主要按鈕在右；沒有時按鈕都靠右。
    dots
      ? h("div", { class: "foot steps" }, other !== undefined && button(other, "back"), dots, next ?? false)
      : h("div", { class: "foot" }, h("span", { class: "gap" }), other !== undefined && button(other), next ?? false),
  );
  heading.focus();
  return next;
}

/** 卡片右邊的圓圈，選了才打勾。 */
export const check = () => {
  const svg = document.createElementNS("http://www.w3.org/2000/svg", "svg");
  svg.setAttribute("viewBox", "0 0 16 16");
  const path = document.createElementNS("http://www.w3.org/2000/svg", "path");
  path.setAttribute("d", "M3 8.5 6.5 12 13 4.5");
  svg.append(path);
  return h("span", { class: "ck" }, svg);
};

/** 進度條；`verb` 是「安裝」、「更新」或「移除」。 */
export function progressBar(verb: string) {
  const fill = h("i");
  const track = h("div", { class: "bar", role: "progressbar", "aria-valuemin": 0, "aria-valuemax": 100, "aria-label": `${verb}進度` }, fill);
  const now = h("p", { class: "now", "aria-live": "polite" });
  return {
    body: [track, now],
    draw({ value, item }: Progress, instead?: string) {
      const percent = Math.round(value * 100);
      fill.style.width = `${percent}%`;
      track.setAttribute("aria-valuenow", String(percent));
      const text = instead ?? (item ? `正在${verb}：${item}` : "");
      // 一樣的字不重寫，報讀軟體才不會一直讀。
      if (now.textContent !== text) now.textContent = text;
    },
  };
}

document.getElementById("minimize")!.addEventListener("click", () => void api.minimize());
document.getElementById("close")!.addEventListener("click", () => void api.close());

/** 文字放大時視窗跟著放大。畫第一個畫面之前呼叫。 */
export const fit = () => api.fit(parseFloat(getComputedStyle(document.documentElement).fontSize) / 16).catch(() => {});
