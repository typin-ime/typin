// 導覽與換頁。每一頁的內容在 catalog.ts、customize.ts、packs.ts、updates.ts、about.ts。

import { aboutPage } from "./about.js";
import { api, type Options } from "./api.js";
import { pages, type Page, type Row } from "./catalog.js";
import { customizePage } from "./customize.js";
import { learnedPage } from "./learned.js";
import { packsPage } from "./packs.js";
import { setUpSearch } from "./search.js";
import { changedEvent, withKeys } from "./shortcuts.js";
import "./titlebar.js";
import { updatesPage } from "./updates.js";
import { attempt, h, head, icon, tip } from "./ui.js";

const content = document.getElementById("content")!;
const nav = document.getElementById("nav")!;

const links = new Map(
  pages.map((page) => [page.id, h("a", { href: `#${page.id}` }, icon(page.icon), page.title)]),
);
document.getElementById("pages")!.append(...[...links.values()].map((a) => h("li", {}, a)));

/** 標題，有副作用的旁邊加提示。 */
const titleOf = ({ id, title, caution }: Row) =>
  caution ? h("span", { class: "titled" }, title, tip(title, caution, `tip-${id}`)) : title;

function rowCard(row: Row, options: Options) {
  const control = row.control?.(options);
  const { end, panel } = control instanceof HTMLElement ? { end: [control], panel: null } : (control ?? { end: [], panel: null });
  return h("div", { class: "card", id: `row-${row.id}` }, head(row.icon, titleOf(row), withKeys(row.description, options), ...end), panel);
}

const sections = (page: Page, options: Options) =>
  page.sections.flatMap((s) => [s.title ? h("h2", {}, s.title) : null, ...s.rows.map((r) => rowCard(r, options))]);

/** 目前的選項；搜尋結果的說明也要寫出現在的快捷鍵。 */
let known: Options | undefined;

async function draw(page: Page, row?: string) {
  if (page.id === "customize") return customizePage(content, row);
  if (page.id === "lexicon") return packsPage(content, row);
  if (page.id === "learned") return learnedPage(content);
  if (page.id === "updates") return updatesPage(content);
  if (page.id === "about") return aboutPage(content);
  const options = await api.options();
  known = options;
  content.replaceChildren(h("section", {}, h("h1", {}, page.title), ...sections(page, options)));
  // 說明裡提到的快捷鍵改了，就跟著換。
  content.firstElementChild!.addEventListener(changedEvent, () => {
    for (const row of page.sections.flatMap((s) => s.rows)) {
      const text = document.querySelector(`#row-${row.id} .t2`);
      if (text) text.textContent = withKeys(row.description, options);
    }
  });
}

const current = () => pages.find((p) => `#${p.id}` === location.hash) ?? pages[0]!;

/** 換到網址指的那一頁；`row` 是搜尋選到的項目，捲過去並閃一下。 */
async function navigate(row?: string) {
  const page = current();
  for (const [id, link] of links) {
    if (id === page.id) link.setAttribute("aria-current", "page");
    else link.removeAttribute("aria-current");
  }
  await attempt(() => draw(page, row));
  content.scrollTop = 0;
  const target = row && document.getElementById(`row-${row}`);
  if (target) {
    target.scrollIntoView({ block: "center" });
    target.classList.add("found");
    const control = target.querySelector<HTMLElement>(":is(input, select, button):not(.tip *)");
    if (control) control.focus();
    else {
      target.tabIndex = -1;
      target.focus();
    }
  }
}

const closeNav = () => {
  if (nav.matches(":popover-open")) nav.hidePopover();
};

let pendingRow: string | undefined;
addEventListener("hashchange", () => {
  const row = pendingRow;
  pendingRow = undefined;
  closeNav();
  void navigate(row);
});
nav.addEventListener("click", (e) => {
  // 點目前這一頁不會觸發 hashchange，選單要自己收起來。
  if ((e.target as Element).closest("a")?.hash !== location.hash) return;
  closeNav();
  // 「自訂」有兩層，再點一次回到第一層。
  if (current().id === "customize") void navigate();
});
setUpSearch((page, row) => {
  if (current() === page) void navigate(row.id);
  else {
    pendingRow = row.id;
    location.hash = page.id;
  }
}, (row) => (known ? withKeys(row.description, known) : row.description));

if (!location.hash) history.replaceState(null, "", `#${pages[0]!.id}`);
void navigate();
