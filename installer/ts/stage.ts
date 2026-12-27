// 左邊的狗狗和牠說的話。都是裝飾：意思在右邊也有，所以報讀軟體不讀，減少動態效果時不動。

import type { FeatureId } from "./api.js";
import { h } from "./ui.js";

const stage = document.getElementById("stage")!;
const pup = document.getElementById("pup")!;
const demo = document.getElementById("demo")!;

const calm = matchMedia("(prefers-reduced-motion: reduce)");

/** 一排注音鍵；`wrong` 是按錯的那一個。 */
const keys = (letters: string, wrong = -1) =>
  h("div", { class: "ks" }, ...[...letters].map((letter, i) => h("i", { class: i === wrong ? "bad" : "", "--i": i }, letter)));
/** `order` 是第幾個出現。 */
const words = (text: string, order: number, size: "" | "sm" = "") => h("div", { class: `res ${size}`, "--i": order }, text);

const demos: Record<FeatureId, () => Node[]> = {
  mixedEnglish: () => [words("這個 bug 明天修", 0, "sm")],
  fuzzySounds: () => [keys("ㄘㄈㄢˋ"), words("吃飯", 5)],
  toneGuessing: () => [keys("ㄋㄧㄏㄠ"), words("你好", 5)],
  neighbouringKeys: () => [keys("ㄩㄣㄕㄨㄢˊ", 2), words("暈船", 7)],
  emoji: () => [words("笑死", 0), words("😂 🤣 😆 XD", 3)],
  quickPhrases: () => [words("地址", 0), words("臺北市信義區市府路 1 號", 3, "sm")],
  readingLookup: () => [words("犇", 0), keys("ㄅㄣ")],
};

export const showDemo = (feature: FeatureId) => demo.replaceChildren(...demos[feature]());
/** 裝好之後怎麼切換到 Typin。 */
export const showSwitching = () =>
  demo.replaceChildren(h("div", { class: "ks" }, h("i", { "--i": 0 }, "Win"), h("i", { "--i": 1 }, "空白鍵")), words("切換到 Typin", 2, "sm"));
/** 狗狗說一句話，`more` 是下面的小字；空的就不說。 */
export const say = (text: string, more = "") =>
  demo.replaceChildren(...(text ? [words(text, 0, text.length > 6 ? "sm" : ""), ...(more ? [h("div", { class: "more" }, more)] : [])] : []));

/** 打開時跳一下，關掉時歪頭。 */
export function react(happy: boolean) {
  pup.classList.remove("hop", "shake");
  void pup.getBoundingClientRect();
  pup.classList.add(happy ? "hop" : "shake");
}

const letters = "ㄅㄆㄇㄈㄉㄊㄋㄌㄍㄎㄏㄐㄑㄒㄓㄔㄕㄖㄗㄘㄙ";
const flyingKey = () => h("span", { class: "fly" }, letters.charAt(Math.random() * letters.length));

/** 嘴角往下；選了刪除時用。 */
export const sulk = (on: boolean) => pup.classList.toggle("sad", on);

// 臉跟著滑鼠轉一點點。
const look = document.getElementById("look")!;
addEventListener("pointermove", (e) => {
  if (calm.matches) return;
  const face = pup.getBoundingClientRect();
  const turn = (distance: number, most: number) => Math.max(-most, Math.min(most, distance / 40));
  const x = turn(e.clientX - face.left - face.width / 2, 8);
  const y = turn(e.clientY - face.top - face.height / 2, 6);
  look.style.transform = `translate(${x}px, ${y}px)`;
});
document.documentElement.addEventListener("pointerleave", () => (look.style.transform = ""));

let meal = 0;

/** 安裝時注音鍵從右邊飛進狗狗嘴裡。 */
export function eat(eating: boolean) {
  clearInterval(meal);
  pup.classList.toggle("eat", eating);
  if (!eating) return;
  meal = window.setInterval(() => {
    if (calm.matches) return;
    const key = flyingKey();
    stage.append(key);
    const x = stage.clientWidth / 2 - key.offsetWidth / 2;
    const mouth = pup.getBoundingClientRect();
    const y = mouth.top + mouth.height * 0.6;
    const from = stage.clientHeight * (0.6 + Math.random() * 0.2);
    key.animate(
      [
        { transform: `translate(${stage.clientWidth}px, ${from}px) rotate(50deg)`, opacity: 1 },
        { transform: `translate(${x + 50}px, ${from - 70}px) rotate(-20deg)`, opacity: 1, offset: 0.5 },
        { transform: `translate(${x}px, ${y}px) scale(.25)`, opacity: 1 },
      ],
      { duration: 620, easing: "cubic-bezier(.25, .8, .5, 1)" },
    ).onfinish = () => key.remove();
  }, 520);
}

/** 裝好時注音鍵灑出來。 */
export function celebrate() {
  react(true);
  if (calm.matches) return;
  const count = 14;
  for (let i = 0; i < count; i++) {
    const key = flyingKey();
    stage.prepend(key);
    const angle = Math.PI * (1.1 + (0.8 * i) / (count - 1));
    const distance = 120 + Math.random() * 70;
    const [x, y] = [stage.clientWidth / 2 - key.offsetWidth / 2, stage.clientHeight * 0.28];
    const at = (far: number) => x + Math.cos(angle) * distance * far;
    key.animate(
      [
        { transform: `translate(${x}px, ${y}px) scale(.3)`, opacity: 1 },
        { transform: `translate(${at(1)}px, ${y + Math.sin(angle) * distance * 0.7}px) rotate(${Math.random() * 200 - 100}deg)`, opacity: 1, offset: 0.45 },
        { transform: `translate(${at(1.3)}px, ${stage.clientHeight * 0.86}px) rotate(${Math.random() * 400 - 200}deg)`, opacity: 0 },
      ],
      { duration: 1500 + Math.random() * 500, easing: "cubic-bezier(.2, .8, .4, 1)" },
    ).onfinish = () => key.remove();
  }
}

// 移除時代表使用者的詞的五顆鍵。位置以 280 px 寬的舞台為準，文字放大時跟著放大。
let mine: HTMLElement[] = [];
let eaten = 0;
type Place = [x: number, y: number, turn: number];
const places: Place[] = [[32, 252, -7], [77, 246, 4], [122, 249, -3], [167, 245, 6], [212, 251, -5]];

const at = ([x, y, turn]: Place, scale = 1) => {
  const unit = stage.clientWidth / 280;
  return `translate(${x * unit}px, ${y * unit}px) rotate(${turn}deg) scale(${scale})`;
};
/** 停在最後的樣子；減少動態效果時直接跳到那裡。 */
const move = (key: HTMLElement, frames: Keyframe[], options: KeyframeAnimationOptions) =>
  key.animate(frames, { fill: "both", ...options, ...(calm.matches && { duration: 0, delay: 0 }) });

/** 留著：鍵從上面掉下來排好。 */
export function layKeys() {
  mine.forEach((key) => key.remove());
  eaten = 0;
  mine = places.map((place, i) => {
    const [x, y, turn] = place;
    const key = h("span", { class: "fly mine" }, letters.charAt(i));
    stage.insertBefore(key, demo);
    move(
      key,
      [
        { transform: at([x, -60, turn * 8]), easing: "ease-in" },
        { transform: at(place), offset: 0.6, easing: "ease-out" },
        { transform: at([x, y - 14, turn]), offset: 0.78, easing: "ease-in" },
        { transform: at(place) },
      ],
      { duration: 620, delay: i * 70 },
    );
    return key;
  });
}

/** 刪除：鍵往兩邊滾出畫面。 */
export function dropKeys() {
  const delays = [140, 60, 200, 0, 110];
  mine.forEach((key, i) => {
    const place = places[i]!;
    const [x, y, turn] = place;
    const side = i < 2 || (i === 2 && Math.random() < 0.5) ? -1 : 1;
    move(
      key,
      [
        { transform: at(place), easing: "ease-out" },
        { transform: at([x + side * 18, y - 34, turn + side * 40]), offset: 0.3, easing: "ease-in" },
        { transform: at([x + side * 90, 540, side * 260]) },
      ],
      { duration: 760, delay: delays[i]! },
    );
  });
}

/** 移除時狗狗照進度把鍵一顆一顆收進嘴裡；都吃完才回來。 */
export async function eatKeys(progress: number) {
  const until = Math.floor(progress * mine.length);
  const bites = [];
  for (; eaten < until; eaten++) {
    const place = places[eaten]!;
    const [x, , turn] = place;
    const bite = move(
      mine[eaten]!,
      [
        { transform: at(place) },
        { transform: at([122 + (x - 122) * 0.5, 175, turn * 5]), offset: 0.55 },
        { transform: at([122, 140, 0], 0.2), opacity: 1, offset: 0.97 },
        { transform: at([122, 140, 0], 0.2), opacity: 0 },
      ],
      { duration: 520, delay: bites.length * 160, easing: "ease-in-out" },
    );
    bites.push(bite.finished);
  }
  if (bites.length === 0) return;
  pup.classList.add("eat");
  await Promise.all(bites);
  pup.classList.remove("eat");
}
