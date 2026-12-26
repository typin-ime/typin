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
/** 狗狗說一句話；空的就不說。 */
export const say = (text: string) => demo.replaceChildren(...(text ? [words(text, 0, text.length > 5 ? "sm" : "")] : []));

/** 打開時跳一下，關掉時歪頭。 */
export function react(happy: boolean) {
  pup.classList.remove("hop", "shake");
  void pup.getBoundingClientRect();
  pup.classList.add(happy ? "hop" : "shake");
}

const letters = "ㄅㄆㄇㄈㄉㄊㄋㄌㄍㄎㄏㄐㄑㄒㄓㄔㄕㄖㄗㄘㄙ";
const flyingKey = () => h("span", { class: "fly" }, letters.charAt(Math.random() * letters.length));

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
