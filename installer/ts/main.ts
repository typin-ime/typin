// 安裝與首次使用（mockup 2026-12-installer.html 的 install-1a 到 1n）。

import { api, type FeatureId, type Outcome, type Progress } from "./api.js";
import { celebrate, eat, react, say, showDemo } from "./stage.js";
import { h } from "./ui.js";

const pane = document.getElementById("pane")!;

const names: Record<FeatureId, string> = {
  mixedEnglish: "中英混打",
  fuzzySounds: "模糊音",
  toneGuessing: "自動補聲調",
  neighbouringKeys: "鄰鍵容錯",
  emoji: "表情符號與顏文字",
  quickPhrases: "快速片語",
  readingLookup: "讀音查詢",
};

// 文字放大時視窗跟著放大。
const textScale = () => parseFloat(getComputedStyle(document.documentElement).fontSize) / 16;
await api.fit(textScale()).catch(() => {});
const { update, features, packs } = await api.start();
/** 沒有主題詞庫可以選時跳過那一步。 */
const steps = packs.length > 0 ? 5 : 4;
const verb = update ? "更新" : "安裝";
document.title = `${verb} Typin 注音`;

interface Button {
  label: string;
  run: () => void;
}
interface Screen {
  title: string;
  body: (Node | false)[];
  /** 第幾步，0 起算；不在流程裡的畫面沒有。 */
  step?: number;
  main?: Button;
  other?: Button;
  /** 一開始的焦點；省略時是標題。 */
  focus?: HTMLElement;
}

const button = ({ label, run }: Button, kind = "") => h("button", { type: "button", class: `b ${kind}`, onclick: run }, label);
const paragraph = (text: string) => h("p", { class: "big" }, text);

/** 換畫面。焦點放在標題，報讀軟體會讀出來；這時按 Enter 等於按主要按鈕。 */
function show({ title, body, step, main, other, focus }: Screen) {
  const dots =
    step !== undefined &&
    h(
      "div",
      { class: "dots", id: "dots", role: "img", "aria-label": `第 ${step + 1} 步，共 ${steps} 步` },
      ...Array.from({ length: steps }, (_, i) => h("i", { class: i === step ? "on" : "" })),
    );
  const next = main && button(main, "p");
  const heading = h("h1", { tabindex: -1, ...(dots && { "aria-describedby": "dots" }) }, title);
  heading.addEventListener("keydown", (e) => {
    if (e.key === "Enter") next?.click();
  });
  pane.replaceChildren(
    h("div", { class: "in" }, heading, h("div", { class: "body" }, ...body.filter((node) => node !== false))),
    h("div", { class: "foot" }, dots, h("span", { class: "gap" }), other !== undefined && button(other), next ?? false),
  );
  (focus ?? heading).focus();
}

function welcome() {
  say(update ? "又見面了" : "嗨！");
  if (update) {
    show({
      title: "更新 Typin 注音",
      body: [paragraph("你的設定和詞庫都會保留。")],
      main: { label: "更新", run: install },
    });
  } else {
    show({
      title: "安裝 Typin 注音",
      body: [paragraph("原本的輸入法會保留。")],
      step: 0,
      main: { label: "開始", run: chooseFeatures },
    });
  }
}

function chooseFeatures() {
  let current: HTMLElement | null = null;
  const rows = features.map((feature, i) => {
    const see = () => {
      if (current === row) return;
      current?.classList.remove("cur");
      current = row;
      row.classList.add("cur");
      showDemo(feature.id);
    };
    const row = h(
      "button",
      {
        type: "button",
        class: "o",
        role: "switch",
        "aria-checked": String(feature.on),
        "--i": i,
        onpointerenter: see,
        onfocus: see,
        onclick: () => {
          feature.on = !feature.on;
          row.setAttribute("aria-checked", String(feature.on));
          react(feature.on);
        },
      },
      names[feature.id],
      h("span", { class: "sw" }),
    );
    if (feature.id === "neighbouringKeys") see();
    return row;
  });
  show({
    title: "想用哪些功能？",
    body: [h("div", { class: "opts" }, ...rows)],
    step: 1,
    main: packs.length > 0 ? { label: "下一步", run: choosePacks } : { label: "安裝", run: install },
    other: { label: "上一步", run: welcome },
  });
  react(true);
}

const check = () => {
  const svg = document.createElementNS("http://www.w3.org/2000/svg", "svg");
  svg.setAttribute("viewBox", "0 0 16 16");
  const path = document.createElementNS("http://www.w3.org/2000/svg", "path");
  path.setAttribute("d", "M3 8.5 6.5 12 13 4.5");
  svg.append(path);
  return h("span", { class: "ck" }, svg);
};

function choosePacks() {
  const cards = packs.map((pack, i) => {
    const card = h(
      "button",
      {
        type: "button",
        class: "k",
        role: "checkbox",
        "aria-checked": String(pack.on),
        "--i": i,
        onclick: () => {
          pack.on = !pack.on;
          card.setAttribute("aria-checked", String(pack.on));
          say(pack.on ? (pack.samples[0] ?? "") : "下次再說");
          react(pack.on);
        },
      },
      h("span", {}, h("b", {}, pack.name), h("span", {}, pack.samples.join("、"))),
      check(),
    );
    return card;
  });
  say("要帶哪幾包？");
  show({
    title: "選擇主題詞庫",
    body: [h("div", { class: "packs" }, ...cards)],
    step: 2,
    main: { label: "安裝", run: install },
    other: { label: "上一步", run: chooseFeatures },
  });
  react(true);
}

/** 安裝到哪裡了；問要不要停止時還在繼續。 */
let progress: Progress = { value: 0, item: null };
/** 正在顯示進度的元素；沒有在顯示時是 `null`。 */
let bar: { track: HTMLElement; fill: HTMLElement; now: HTMLElement } | null = null;
let stopping = false;

function drawProgress() {
  if (!bar) return;
  const percent = Math.round(progress.value * 100);
  bar.fill.style.width = `${percent}%`;
  bar.track.setAttribute("aria-valuenow", String(percent));
  const text = stopping ? "正在停止…" : progress.item ? `正在${verb}：${progress.item}` : "";
  // 一樣的字不重寫，報讀軟體才不會一直讀。
  if (bar.now.textContent !== text) bar.now.textContent = text;
}

addEventListener("installing", ({ detail }) => {
  progress = { value: detail.value, item: detail.item ?? progress.item };
  drawProgress();
});

function showProgress() {
  const fill = h("i");
  const title = `${verb}中`;
  const track = h("div", { class: "bar", role: "progressbar", "aria-valuemin": 0, "aria-valuemax": 100, "aria-label": `${verb}進度` }, fill);
  const now = h("p", { class: "now", "aria-live": "polite" });
  bar = { track, fill, now };
  show({ title, body: [track, now], ...(!update && { step: steps - 2 }) });
  drawProgress();
}

async function install() {
  progress = { value: 0, item: null };
  stopping = false;
  say("");
  eat(true);
  showProgress();
  const outcome = await api
    .install(features, packs.filter((pack) => pack.on).map((pack) => pack.name))
    .catch((e): Outcome => ({ kind: "failed", message: `${String(e)}。` }));
  bar = null;
  eat(false);
  finish(outcome);
}

function askToStop() {
  bar = null;
  show({
    title: `要停止${verb}嗎？`,
    body: [paragraph(`停止後會恢復成${verb}前的樣子。`)],
    main: { label: `繼續${verb}`, run: showProgress },
    other: {
      label: "停止",
      run: () => {
        stopping = true;
        void api.stop();
        showProgress();
      },
    },
  });
}

addEventListener("closing", () => {
  if (bar && !stopping) askToStop();
});

function finish(outcome: Outcome) {
  const quit = () => void api.close();
  const retry = (label: string): Pick<Screen, "main" | "other"> => ({
    main: { label, run: install },
    other: { label: "關閉", run: quit },
  });
  switch (outcome.kind) {
    case "cancelled":
      return show({
        title: `已取消${verb}`,
        body: [paragraph(`這台電腦已恢復成${verb}前的樣子。`)],
        ...retry(`重新${verb}`),
      });
    case "failed":
      return show({
        title: `沒有${verb}成功`,
        body: [paragraph(`${outcome.message}這台電腦沒有任何改變。`)],
        ...retry("再試一次"),
      });
  }
  const problem =
    outcome.kind === "doneExcept" && h("p", { class: "big problem" }, `有些選擇沒有存成功，可以在「Typin 設定」裡改。${outcome.message}`);
  const main = { label: "完成", run: quit };
  say("好了！");
  if (update) {
    show({ title: "更新好了", body: [paragraph("可以繼續打字了。"), problem], main });
  } else {
    const input = h("input", { class: "try", "aria-label": "試打一句", placeholder: "在這裡打字", autocomplete: "off", spellcheck: "false", oninput: () => react(true) });
    show({
      title: "裝好了，試打一句",
      body: [
        h("div", { class: "combo", id: "combo" }, h("kbd", {}, "Win"), h("kbd", {}, "空白鍵"), "切換到 Typin"),
        input,
        problem,
      ],
      step: steps - 1,
      main,
      focus: input,
    });
    input.setAttribute("aria-describedby", "combo");
  }
  celebrate();
}

document.getElementById("minimize")!.addEventListener("click", () => void api.minimize());
document.getElementById("close")!.addEventListener("click", () => void api.close());
welcome();
