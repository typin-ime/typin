// 移除（mockup 2026-12-installer.html 的 remove-1a 起）。

import { api, type Outcome, type Progress } from "./api.js";
import { check, fit, paragraph, progressBar, show } from "./pane.js";
import { dropKeys, eatKeys, layKeys, react, say, sulk } from "./stage.js";
import { h } from "./ui.js";

await fit();
const { words } = await api.startRemoving();

const LOST = "刪了救不回來";
const quit = () => void api.close();

function choose() {
  let erase = false;
  const pick = (value: boolean) => {
    erase = value;
    sulk(erase);
    const what = erase ? LOST : "幫你留著";
    if (words > 0) say(`${words} 個詞`, what);
    else say(what);
    if (!go) return;
    go.textContent = erase ? "移除並刪除" : "移除";
    go.classList.toggle("danger", erase);
    warning.hidden = !erase;
    react(!erase);
    if (erase) dropKeys();
    else layKeys();
  };
  const card = (value: boolean, label: string, i: number) =>
    h(
      "label",
      { class: "k one", "--i": i },
      h("input", {
        type: "radio",
        name: "mine",
        checked: !value,
        onchange: () => pick(value),
        ...(value && { "aria-description": LOST }),
      }),
      h("b", {}, label),
      check(),
    );
  // 狗狗會說，但視窗太窄時看不到牠。
  const warning = h("p", { class: "big warning", hidden: true }, `${LOST}。`);
  let go: HTMLButtonElement | undefined;
  pick(false);
  go = show({
    title: "移除 Typin",
    body: [
      h("div", { class: "packs", role: "radiogroup", "aria-label": "你的詞和設定" }, card(false, "留著我的詞和設定", 0), card(true, "刪除我的詞和設定", 1)),
      warning,
    ],
    main: { label: "移除", run: () => void remove(erase) },
    other: { label: "取消", run: quit },
  });
  layKeys();
}

let progress: Progress = { value: 0, item: null };
let bar: ReturnType<typeof progressBar> | null = null;
let eating = false;

addEventListener("removing", ({ detail }) => {
  progress = { value: detail.value, item: detail.item ?? progress.item };
  bar?.draw(progress);
  if (eating) eatKeys(progress.value);
});

async function remove(erase: boolean) {
  progress = { value: 0, item: null };
  bar = progressBar("移除");
  eating = !erase;
  say("");
  show({ title: "移除中", short: true, body: bar.body });
  const outcome = await api.remove(erase).catch((e): Outcome => ({ kind: "failed", message: `${String(e)}。` }));
  bar = null;
  if (eating) await eatKeys(outcome.kind === "failed" ? 0 : 1);
  eating = false;
  sulk(false);
  if (outcome.kind === "failed" || outcome.kind === "cancelled") {
    const reason = outcome.kind === "failed" ? outcome.message : "";
    return show({
      title: "沒有移除成功",
      short: true,
      body: [paragraph(`${reason}這台電腦沒有任何改變。`)],
      main: {
        label: "再試一次",
        run: () => {
          if (!erase) layKeys();
          void remove(erase);
        },
      },
      other: { label: "關閉", run: quit },
    });
  }
  const result =
    outcome.kind === "doneExcept"
      ? `有些東西沒有刪掉，可以自己刪除：${outcome.message}`
      : erase
        ? "你的詞和設定也刪除了。"
        : "你的詞和設定還留著。";
  say("下次見");
  show({ title: "移除好了", short: true, body: [paragraph(result)], main: { label: "完成", run: quit } });
  react(true);
}

choose();
