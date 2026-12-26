// 標題列的搜尋欄：符合的選項列在下面的清單，不換掉目前這一頁（D23）。

import { pages, type Page, type Row } from "./catalog.js";
import { packRows } from "./packs.js";
import { h, icon } from "./ui.js";

const input = document.getElementById("search") as HTMLInputElement;
const flyout = document.getElementById("found")!;
const list = document.getElementById("found-list")!;
const none = document.getElementById("found-none")!;
const status = document.getElementById("found-status")!;

interface Match {
  page: Page;
  row: Row;
}

/** 說明裡的快捷鍵換成目前的鍵。 */
let describe = (row: Row) => row.description;

/** 有哪些主題詞庫要問過才知道，每次開始搜尋時更新。 */
let lexicon: Row[] = [];

/** 名稱開頭就符合的排最前面，再來是名稱其他地方、說明或頁名符合的；同級的照頁面上的順序。 */
function find(query: string): Match[] {
  const has = (text: string) => text.toLowerCase().includes(query.toLowerCase());
  const rank = ({ page, row }: Match) => {
    if (row.title.toLowerCase().startsWith(query.toLowerCase())) return 0;
    if (has(row.title)) return 1;
    return has(`${describe(row)}${row.caution ?? ""}${page.title}`) ? 2 : 3;
  };
  const all = pages.flatMap((page) =>
    [...page.sections.flatMap((s) => s.rows), ...(page.id === "lexicon" ? lexicon : [])].map((row) => ({ page, row })),
  );
  return all.filter((match) => rank(match) < 3).sort((a, b) => rank(a) - rank(b));
}

/** `open` 跳到選到的項目；`description` 是畫面上那一項的說明。 */
export function setUpSearch(open: (page: Page, row: Row) => void, description: (row: Row) => string) {
  describe = description;
  let matches: Match[] = [];
  let selected = 0;

  const select = (index: number) => {
    selected = index;
    [...list.children].forEach((option, i) => option.setAttribute("aria-selected", String(i === index)));
    const option = list.children[index];
    option?.scrollIntoView({ block: "nearest" });
    if (option) input.setAttribute("aria-activedescendant", option.id);
    else input.removeAttribute("aria-activedescendant");
  };
  const close = () => {
    flyout.hidden = true;
    input.setAttribute("aria-expanded", "false");
    input.removeAttribute("aria-activedescendant");
    status.textContent = "";
  };
  const choose = (match: Match) => {
    input.value = "";
    close();
    open(match.page, match.row);
  };
  const update = () => {
    const query = input.value.trim();
    if (!query) return close();
    matches = find(query);
    list.replaceChildren(
      ...matches.map((match, i) =>
        h(
          "li",
          { id: `found-${i}`, role: "option", onclick: () => choose(match) },
          icon(match.row.icon),
          h("div", { class: "tx" }, h("div", {}, match.row.title), h("div", { class: "t2" }, describe(match.row))),
          h("span", { class: "where" }, match.page.title),
        ),
      ),
    );
    list.hidden = matches.length === 0;
    none.hidden = matches.length > 0;
    none.textContent = `找不到「${query}」`;
    status.textContent = matches.length > 0 ? `${matches.length} 個項目` : none.textContent;
    flyout.hidden = false;
    input.setAttribute("aria-expanded", String(matches.length > 0));
    select(0);
  };

  input.addEventListener("input", update);
  input.addEventListener("focus", async () => {
    update();
    lexicon = await packRows().catch(() => []);
    if (document.activeElement === input) update();
  });
  input.addEventListener("blur", close);
  // 點清單時焦點留在搜尋欄，清單才不會先關掉。
  flyout.addEventListener("mousedown", (e) => e.preventDefault());
  input.addEventListener("keydown", (e) => {
    // 組字中的方向鍵、Enter 和 Esc 是給輸入法的。
    if (e.isComposing) return;
    if (e.key === "Escape") {
      e.preventDefault();
      input.value = "";
      close();
    }
    if (flyout.hidden || matches.length === 0) return;
    const match = matches[selected];
    if (e.key === "Enter" && match) {
      e.preventDefault();
      choose(match);
    }
    if (e.key === "ArrowDown" || e.key === "ArrowUp") {
      e.preventDefault();
      select((selected + (e.key === "ArrowDown" ? 1 : -1) + matches.length) % matches.length);
    }
  });
}
