// 更新頁（mockup `set-3h`、`set-3q` 到 `set-3s`）。

import { api, type Updates } from "./api.js";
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

export async function updatesPage(content: HTMLElement) {
  let updates = await api.updates();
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
    ),
  );
  if (checking) void check();
}
