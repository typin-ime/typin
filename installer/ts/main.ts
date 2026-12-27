// 安裝與首次使用（mockup 2026-12-installer.html 的 install-1a 到 1n）。

import { api, type FeatureId, type Outcome, type Progress } from "./api.js";
import { check, fit, paragraph, progressBar, show, type Screen } from "./pane.js";
import { celebrate, eat, react, say, showDemo, showSwitching } from "./stage.js";
import { h } from "./ui.js";

const names: Record<FeatureId, string> = {
  mixedEnglish: "中英混打",
  fuzzySounds: "模糊音",
  toneGuessing: "自動補聲調",
  neighbouringKeys: "鄰鍵容錯",
  emoji: "表情符號與顏文字",
  quickPhrases: "快速片語",
  readingLookup: "讀音查詢",
};

await fit();
const { update, features, packs } = await api.start();
/** 沒有主題詞庫可以選時跳過那一步。 */
const steps = packs.length > 0 ? 5 : 4;
const verb = update ? "更新" : "安裝";
document.title = `${verb} Typin`;

function welcome() {
  say(update ? "又見面了" : "嗨！");
  if (update) {
    show({
      title: "更新 Typin",
      short: true,
      body: [paragraph("你的設定和詞庫都會保留。")],
      main: { label: "更新", run: install },
    });
  } else {
    show({
      title: "安裝 Typin",
      body: [],
      step: [0, steps],
      short: true,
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
    step: [1, steps],
    main: packs.length > 0 ? { label: "下一步", run: choosePacks } : { label: "安裝", run: install },
    other: { label: "上一步", run: welcome },
  });
  react(true);
}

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
    step: [2, steps],
    main: { label: "安裝", run: install },
    other: { label: "上一步", run: chooseFeatures },
  });
  react(true);
}

/** 安裝到哪裡了；問要不要停止時還在繼續。 */
let progress: Progress = { value: 0, item: null };
/** 正在顯示的進度條；沒有在顯示時是 `null`。 */
let bar: ReturnType<typeof progressBar> | null = null;
let stopping = false;

const drawProgress = () => bar?.draw(progress, stopping ? "正在停止…" : undefined);

addEventListener("installing", ({ detail }) => {
  progress = { value: detail.value, item: detail.item ?? progress.item };
  drawProgress();
});

function showProgress() {
  bar = progressBar(verb);
  show({ title: `${verb}中`, short: true, body: bar.body, ...(!update && { step: [steps - 2, steps] }) });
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
    short: true,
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
        short: true,
        body: [paragraph(`這台電腦已恢復成${verb}前的樣子。`)],
        ...retry(`重新${verb}`),
      });
    case "failed":
      return show({
        title: `沒有${verb}成功`,
        short: true,
        body: [paragraph(`${outcome.message}這台電腦沒有任何改變。`)],
        ...retry("再試一次"),
      });
  }
  const problem =
    outcome.kind === "doneExcept" && h("p", { class: "big problem" }, `有些選擇沒有存成功，可以在「Typin 設定」裡改。${outcome.message}`);
  const failed = h("p", { class: "big problem", role: "alert" });
  // 已經開著的程式要重開才用得到剛裝好的輸入法，更新時則是還在用舊版。檔案總管這類的不好自己重開。
  const restart = () => api.restart().catch(() => (failed.textContent = "沒有重新啟動成功，請從「開始」重新啟動。"));
  const buttons = {
    main: { label: "重新啟動", run: () => void restart() },
    careful: true,
    other: { label: "稍後", run: quit },
  };
  if (update) {
    say("好了！");
    show({ title: "更新好了", short: true, body: [paragraph("重新啟動電腦，就會換成新版。"), problem, failed], ...buttons });
  } else {
    showSwitching();
    show({
      title: "裝好了",
      short: true,
      body: [paragraph("重新啟動電腦，就能開始打字。"), h("p", { class: "aside" }, "按 Win＋空白鍵切換到 Typin。"), problem, failed],
      step: [steps - 1, steps],
      ...buttons,
    });
  }
  celebrate();
}

welcome();
