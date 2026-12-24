// 自製標題列的視窗按鈕（D20）。滑鼠由 Rust 端蓋在上面的子視窗處理（settings/src/caption.rs），
// 這裡只畫樣子、回報位置；鍵盤和螢幕報讀器按的是這裡的按鈕。

import { api, type CaptionButton } from "./api.js";

const box = document.getElementById("caption")!;
const buttons = [...box.querySelectorAll("button")];
const maximize = document.getElementById("maximize")!;

async function place() {
  const { left, top, right, bottom } = box.getBoundingClientRect();
  const [x, y, r, b] = [left, top, right, bottom].map((v) => Math.round(v * devicePixelRatio)) as [number, number, number, number];
  const maximized = await api.placeCaptionButtons({ x, y, width: r - x, height: b - y });
  maximize.textContent = String.fromCodePoint(maximized ? 0xe923 : 0xe922);
  maximize.setAttribute("aria-label", maximized ? "還原" : "最大化");
}

addEventListener("caption", (e) => {
  const { hovered, pressed } = (e as CustomEvent<{ hovered: number | null; pressed: number | null }>).detail;
  buttons.forEach((button, i) => {
    button.classList.toggle("hovered", i === hovered);
    button.classList.toggle("pressed", i === hovered && i === pressed);
  });
});
for (const button of buttons) {
  button.addEventListener("click", () => void api.pressCaptionButton(button.id as CaptionButton));
}

/** 視窗沒有焦點時，標題列的文字和按鈕變淡。 */
const showActive = () => document.body.classList.toggle("inactive", !document.hasFocus());
addEventListener("focus", showActive);
addEventListener("blur", showActive);
showActive();

// 換到縮放不同的螢幕時，按鈕的大小可能不變，所以視窗大小也要看。
addEventListener("resize", () => void place());
new ResizeObserver(() => void place()).observe(box);
