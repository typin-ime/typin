// 學習紀錄頁（mockup `set-3b`、`3c`、`3i`）：學到的偏好與不再優先。

import { api, type LearnedChanged, type LearnedItem, type LearnedView, type Options } from "./api.js";
import { forgetAllRow } from "./catalog.js";
import { withKeys } from "./shortcuts.js";
import { attempt, button, count, h, head, icon, toast } from "./ui.js";

type Tab = "preferences" | "rejected";
type Sort = "recent" | "strength";

let activeTab: Tab = "preferences";
let query = "";
let sort: Sort = "recent";
let shown: HTMLElement | null = null;

function relativeDay(daysAgo: number): string {
  if (daysAgo === 0) return "今天";
  if (daysAgo === 1) return "昨天";
  if (daysAgo < 7) return `${daysAgo} 天前`;
  if (daysAgo < 14) return "上週";
  if (daysAgo < 30) return `${Math.floor(daysAgo / 7)} 週前`;
  if (daysAgo < 365) return `${Math.floor(daysAgo / 30)} 個月前`;
  return `${Math.floor(daysAgo / 365)} 年前`;
}

function contextText(contexts: string[]): string {
  if (contexts.length === 0) return "";
  const first = contexts[0]!;
  if (contexts.length === 1) return first === "句首" ? "句首" : `接在「${first}」之後`;
  return `接在「${first}」等 ${contexts.length} 個前文之後`;
}

function reasonText(item: LearnedItem, tab: Tab): string {
  const parts: string[] = [];
  const ctx = contextText(item.contexts);
  if (ctx) parts.push(ctx);
  if (tab === "rejected") {
    parts.push("在候選窗按過「別再這樣選」");
  } else {
    if (item.picks > 0) parts.push(`手動選過 ${count(item.picks)} 次`);
    if (item.uses > 0) parts.push(`送出過 ${count(item.uses)} 次`);
    if (parts.length === 0) parts.push("手動選字記住的偏好");
  }
  return parts.join("　");
}

function matches(item: LearnedItem, q: string): boolean {
  const needle = q.trim();
  if (!needle) return true;
  const compact = needle.replace(/\s+/g, "");
  return (
    item.word.includes(needle) ||
    item.reading.includes(needle) ||
    item.reading.replace(/\s+/g, "").includes(compact) ||
    item.contexts.some((c) => c.includes(needle))
  );
}

function sortItems(items: LearnedItem[], by: Sort): LearnedItem[] {
  const list = [...items];
  if (by === "strength") {
    list.sort((a, b) => b.score - a.score || a.daysAgo - b.daysAgo || a.word.localeCompare(b.word));
  } else {
    list.sort((a, b) => a.daysAgo - b.daysAgo || b.score - a.score || a.word.localeCompare(b.word));
  }
  return list;
}

function meter(strength: number): HTMLElement {
  const bars = Array.from({ length: 5 }, (_, i) => h("b", { class: i < strength ? "f" : undefined }));
  return h("span", { class: "meter", role: "img", "aria-label": `強度 ${strength}／5` }, ...bars);
}

function confirmForgetAll(view: LearnedView, onDone: (changed: LearnedChanged) => void) {
  const dialog = document.getElementById("forget-all") as HTMLDialogElement;
  const summary = document.getElementById("forget-summary")!;
  const detail = document.getElementById("forget-detail")!;
  const confirm = document.getElementById("forget-confirm") as HTMLButtonElement;

  const pref = view.preferences.length;
  const rej = view.rejected.length;
  const parts: string[] = [];
  if (pref > 0) parts.push(`${count(pref)} 個偏好`);
  if (rej > 0) parts.push(`${count(rej)} 個「不再優先」`);
  summary.textContent = `${parts.join("與 ")}會被清掉，選字回到剛安裝時的樣子。`;
  detail.textContent =
    view.customWords > 0
      ? `${count(view.customWords)} 個自訂詞會保留。清掉之後無法復原；想留一份的話，先複製學習紀錄檔。`
      : "自訂詞會保留。清掉之後無法復原；想留一份的話，先複製學習紀錄檔。";

  confirm.disabled = false;
  confirm.onclick = () => {
    confirm.disabled = true;
    void attempt(async () => {
      const changed = await api.forgetAllLearned();
      dialog.close();
      onDone(changed);
      toast(changed.warning ?? "已忘記全部學習紀錄");
    }).finally(() => {
      confirm.disabled = false;
    });
  };
  dialog.showModal();
}

export async function learnedPage(content: HTMLElement) {
  const [view, options] = await Promise.all([api.learned(), api.options()]);
  draw(content, view, options);
}

function draw(content: HTMLElement, view: LearnedView, options: Options) {
  let current = view;
  const listHost = h("div", { class: "list learned", role: "tabpanel" });
  const prefCount = h("span", { class: "cnt" }, count(view.preferences.length));
  const rejCount = h("span", { class: "cnt" }, count(view.rejected.length));

  const apply = (changed: LearnedChanged, announceWarning = true) => {
    if (announceWarning && changed.warning) toast(changed.warning);
    if (!shown?.isConnected) return;
    current = changed;
    prefCount.textContent = count(current.preferences.length);
    rejCount.textContent = count(current.rejected.length);
    forgetAllBtn.disabled = current.preferences.length + current.rejected.length === 0;
    renderList();
  };

  const undoAction = () => ({
    label: "復原",
    run: () => void attempt(async () => apply(await api.undoLearned())),
  });

  const actionBtn = (
    code: number,
    label: string,
    title: string,
    run: () => Promise<LearnedChanged>,
    successMsg: string,
  ) =>
    h(
      "button",
      {
        type: "button",
        class: "btn icon",
        "aria-label": label,
        title,
        onclick: () =>
          attempt(async () => {
            const changed = await run();
            apply(changed, false);
            toast(changed.warning ?? successMsg, undoAction());
          }),
      },
      icon(code),
    );

  const makeTab = (id: Tab, label: string, badge: HTMLElement, rowId: string) =>
    h(
      "button",
      {
        type: "button",
        id: rowId,
        role: "tab",
        "aria-selected": String(activeTab === id),
        tabindex: activeTab === id ? 0 : -1,
        onclick: () => selectTab(id),
        onkeydown: (e: Event) => {
          const key = (e as KeyboardEvent).key;
          if (key === "ArrowLeft" || key === "ArrowRight") {
            e.preventDefault();
            const next: Tab = activeTab === "preferences" ? "rejected" : "preferences";
            selectTab(next);
            (next === "preferences" ? prefTab : rejTab).focus();
          }
        },
      },
      label,
      badge,
    );

  const prefTab = makeTab("preferences", "學到的偏好", prefCount, "row-learned-preferences");
  const rejTab = makeTab("rejected", "不再優先", rejCount, "row-learned-rejected");

  const selectTab = (tab: Tab) => {
    activeTab = tab;
    prefTab.setAttribute("aria-selected", String(tab === "preferences"));
    prefTab.tabIndex = tab === "preferences" ? 0 : -1;
    rejTab.setAttribute("aria-selected", String(tab === "rejected"));
    rejTab.tabIndex = tab === "rejected" ? 0 : -1;
    renderList();
  };

  const searchInput = h("input", {
    type: "search",
    class: "input",
    placeholder: "搜尋字或注音",
    "aria-label": "搜尋字或注音",
    autocomplete: "off",
    spellcheck: "false",
  }) as HTMLInputElement;
  searchInput.value = query;
  searchInput.addEventListener("input", () => {
    query = searchInput.value;
    renderList();
  });

  const sortSelect = h(
    "select",
    { "aria-label": "排序方式" },
    h("option", { value: "recent" }, "最近用過"),
    h("option", { value: "strength" }, "強度由高到低"),
  ) as HTMLSelectElement;
  sortSelect.value = sort;
  sortSelect.addEventListener("change", () => {
    sort = sortSelect.value as Sort;
    renderList();
  });

  const forgetAllBtn = button("忘記全部", () => confirmForgetAll(current, apply), {
    disabled: current.preferences.length + current.rejected.length === 0,
  });

  const renderList = () => {
    const source = activeTab === "preferences" ? current.preferences : current.rejected;
    const items = sortItems(
      source.filter((item) => matches(item, query)),
      sort,
    );

    if (source.length === 0) {
      const emptyMsg =
        activeTab === "preferences"
          ? "目前還沒有學到的偏好。打字時手動選字或重新轉換，輸入法就會記住你的習慣。"
          : "目前沒有設為「不再優先」的詞。在候選窗按 {reject} 可以壓低不想優先選的詞。";
      listHost.replaceChildren(h("p", { class: "empty" }, withKeys(emptyMsg, options)));
      return;
    }

    if (items.length === 0) {
      listHost.replaceChildren(h("p", { class: "empty" }, `找不到符合「${query.trim()}」的紀錄`));
      return;
    }

    const header = h(
      "div",
      { class: "row th" },
      h("span", {}, activeTab === "preferences" ? "這段讀音現在優先選" : "這段讀音不再優先選"),
      h("span", {}, "強度"),
      h("span", { class: "num" }, activeTab === "preferences" ? "最近一次" : "壓下去的時間"),
      h("span", {}),
    );

    const rows = items.map((item) => {
      const actions =
        activeTab === "preferences"
          ? [
              actionBtn(
                0xe74d,
                `忘記「${item.word}」`,
                `忘記「${item.word}」`,
                () => api.forgetLearned(item.reading, item.word),
                `已忘記「${item.word}」`,
              ),
            ]
          : [
              actionBtn(
                0xe7a7,
                `復原「${item.word}」`,
                `復原「${item.word}」`,
                () => api.restoreRejected(item.reading, item.word),
                `已復原「${item.word}」`,
              ),
              actionBtn(
                0xed1a,
                `讓「${item.word}」完全不出現`,
                "完全不出現",
                () => api.hideLearned(item.reading, item.word),
                `「${item.word}」已設為完全不出現`,
              ),
            ];

      return h(
        "div",
        { class: "row" },
        h(
          "div",
          { class: "entry" },
          h("div", { class: "wd" }, item.word, h("span", { class: "zy" }, item.reading)),
          h("div", { class: "why" }, reasonText(item, activeTab)),
        ),
        meter(item.strength),
        h("span", { class: "num" }, relativeDay(item.daysAgo)),
        h("div", { class: "row-actions" }, ...actions),
      );
    });

    listHost.replaceChildren(header, ...rows);
  };

  renderList();

  const section = h(
    "section",
    {},
    h("h1", {}, "學習紀錄"),
    h("div", { class: "tabs", role: "tablist", "aria-label": "學習紀錄分類" }, prefTab, rejTab),
    h(
      "div",
      { class: "learned-bar" },
      h("div", { class: "search-field" }, searchInput, icon(0xe721)),
      sortSelect,
    ),
    listHost,
    h(
      "div",
      { class: "card forget-all", id: `row-${forgetAllRow.id}` },
      head(forgetAllRow.icon, forgetAllRow.title, forgetAllRow.description, forgetAllBtn),
    ),
  );
  shown = section;
  content.replaceChildren(section);
}
