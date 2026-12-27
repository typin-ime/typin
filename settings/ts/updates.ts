// 更新頁（mockup `set-3h`、`set-3q` 到 `set-3u`）。

import { api, type Model, type Updates } from "./api.js";
import { attempt, button, h, head, icon, message, toast, toggleWith } from "./ui.js";

/** `date` 是哪天幾點，寫成「今天 09:12」。 */
export function when(date: Date, now = new Date()): string {
  const time = date.toLocaleTimeString("zh-Hant-TW", { hour: "2-digit", minute: "2-digit", hour12: false });
  const midnight = (d: Date) => new Date(d.getFullYear(), d.getMonth(), d.getDate()).getTime();
  const days = Math.round((midnight(now) - midnight(date)) / 86_400_000);
  const day = days === 0 ? "今天" : days === 1 ? "昨天" : `${date.getMonth() + 1} 月 ${date.getDate()} 日`;
  return `${day} ${time}`;
}

interface Shown {
  icon: number;
  title: string;
  text?: string;
  /** 右邊的按鈕。 */
  end?: [label: string, run: () => void];
}

const retry = "明天會再試，現在的詞庫照常使用";

function shown({ on, last }: Updates, check: () => void): Shown {
  if (!on) return { icon: 0xe72e, title: "輸入法現在完全不連網", text: "打開自動更新，才會下載新的詞庫與模型" };
  if (!last) return { icon: 0xe895, title: "還沒檢查過", end: ["檢查", check] };
  const checked = `上次檢查：${when(new Date(last.checked))}`;
  switch (last.outcome) {
    case "up-to-date":
      return { icon: 0xe930, title: "已經是最新的", text: checked, end: ["檢查", check] };
    case "updated":
      return { icon: 0xe930, title: "已換上新的詞庫", text: checked, end: ["檢查", check] };
    case "offline":
      return { icon: 0xe7ba, title: "這次沒連上", text: retry, end: ["再試一次", check] };
    case "rejected":
      return { icon: 0xe7ba, title: "下載的檔案有問題，沒有使用", text: retry, end: ["再試一次", check] };
    case "not-saved":
      return { icon: 0xe7ba, title: "新的詞庫存不進這台電腦", text: "看看磁碟空間夠不夠", end: ["再試一次", check] };
    case "needs-newer-program":
      return {
        icon: 0xe7ba,
        title: "先更新 Typin，才能用新的詞庫",
        text: "現在的詞庫照常使用",
        end: ["前往下載", () => attempt(() => api.open({ kind: "releases" }))],
      };
  }
}

/** 正在進行的檢查；換頁再回來時接著顯示。 */
let checking: Promise<Updates> | undefined;
let progress = 0;
let redraw = () => {};
addEventListener("updating", ({ detail }) => {
  progress = detail;
  // 只動進度條，報讀軟體才不會每一格都念一次。
  const bar = document.querySelector<HTMLProgressElement>("#row-updates progress");
  if (bar) bar.value = detail;
  else redraw();
});

/** 只用圖示表示的狀態；滑鼠停留時顯示文字，報讀軟體也會念。 */
const state = (code: number, name: string, kind = "") =>
  h("span", { class: `i ${kind}`, role: "img", "aria-label": name, title: name }, String.fromCodePoint(code));

/** 選字模型的版本與狀態。`refresh` 重新問一次引擎，載入中會一直問到有結果。 */
function modelCard(first: Model) {
  let model = first;
  const text = h("div", { class: "t2" });
  const end = h("div", { class: "end", role: "status" });
  const element = h(
    "div",
    { class: "card", id: "row-model", tabindex: -1 },
    h("div", { class: "head" }, icon(0xe950), h("div", { class: "tx" }, h("div", { class: "t1" }, "選字模型"), text), end),
  );

  const show = () => {
    const version = model.version ? `版本 ${model.version}` : "";
    // 按鈕不見時，焦點留在這一列。
    const focused = end.contains(document.activeElement);
    text.textContent = model.state === "missing" ? "沒有載入，選字準確度會降低" : model.state === "asleep" ? `${version}　開始打字後載入`.trim() : version;
    end.replaceChildren(
      ...{
        ready: [state(0xe73e, "使用中")],
        loading: [state(0xe895, "載入中", "turning")],
        missing: [button("重新載入", () => attempt(reload), { "aria-label": "重新載入選字模型" })],
        asleep: [],
        unknown: [],
      }[model.state],
    );
    if (focused) element.focus();
  };

  let asking = 0;
  const refresh = async () => {
    const mine = ++asking;
    do {
      model = await api.model();
      if (mine !== asking) return;
      show();
      if (model.state === "loading") await new Promise((done) => setTimeout(done, 300));
    } while (model.state === "loading" && mine === asking && element.isConnected);
  };
  const reload = async () => {
    await api.reloadModel();
    await refresh();
    if (model.state === "missing") toast("還是沒有載入，請重新安裝 Typin");
    if (model.state === "ready") toast("選字模型載入好了");
  };

  show();
  return { element, refresh };
}

export async function updatesPage(content: HTMLElement) {
  const [found, firstModel] = await Promise.all([api.updates(), api.model()]);
  let updates = found;
  const model = modelCard(firstModel);
  const symbol = icon(0xe72e);
  const text = h("div", { class: "tx", role: "status" });
  const end = h("div", { class: "end" });

  /** 檢查時按鈕會消失；焦點原本在上面的話，做完要還回去。 */
  let refocus = false;

  const show = () => {
    const now: Shown = !checking || !updates.on
      ? shown(updates, check)
      : progress > 0
        ? { icon: 0xe896, title: "正在下載新的詞庫" }
        : { icon: 0xe895, title: "正在檢查" };
    symbol.textContent = String.fromCodePoint(now.icon);
    const busy = checking && updates.on && progress > 0;
    text.replaceChildren(h("div", { class: "t1" }, now.title));
    if (busy) text.append(h("progress", { value: progress, "aria-label": "下載進度" }));
    if (now.text) text.append(h("div", { class: "t2" }, now.text));
    refocus ||= end.contains(document.activeElement);
    end.replaceChildren(...(now.end ? [button(now.end[0], now.end[1])] : []));
    if (refocus && now.end) {
      refocus = false;
      // 等的時候焦點沒有移到別的地方才還回去。
      if (document.activeElement === document.body) end.querySelector("button")?.focus();
    }
  };

  async function check() {
    if (!checking) {
      progress = 0;
      checking = api.checkUpdates().finally(() => (checking = undefined));
    }
    show();
    try {
      const done = await checking;
      // 檢查到一半關掉了：開關那邊已經換過畫面。
      if (updates.on) updates = done;
      void model.refresh().catch(() => {});
    } catch (e) {
      toast(message(e));
    }
    show();
  }

  redraw = show;
  const auto = toggleWith("自動更新", updates.on, async (on) => {
    updates = await api.setAutoUpdate(on);
    show();
    // 剛關掉又打開時，被停下來的那次要先結束。
    if (on) void Promise.resolve(checking).catch(() => {}).then(check);
  }, (on) => (on ? "開" : "關"));

  show();
  content.replaceChildren(
    h(
      "section",
      {},
      h("h1", {}, "更新"),
      h("div", { class: "card", id: "row-updates" }, h("div", { class: "head status" }, symbol, text, end)),
      h("div", { class: "card", id: "row-auto-update" }, head(0xe895, "自動更新", "每天檢查一次，只下載，不上傳任何東西", auto.element)),
      h("h2", {}, "模型"),
      model.element,
    ),
  );
  if (firstModel.state === "loading") void model.refresh().catch(() => {});
  if (checking) void check();
}
