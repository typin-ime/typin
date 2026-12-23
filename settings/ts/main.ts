// 導覽、搜尋與換頁。每一頁的內容在 catalog.ts、packs.ts、about.ts。

import { aboutPage } from "./about.js";
import { api, type Options } from "./api.js";
import { pages, type Page, type Row } from "./catalog.js";
import { packsPage } from "./packs.js";
import { attempt, h, head, icon, tip } from "./ui.js";

const content = document.getElementById("content")!;
const nav = document.getElementById("nav")!;
const search = document.getElementById("search") as HTMLInputElement;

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
  return h("div", { class: "card", id: `row-${row.id}` }, head(row.icon, titleOf(row), row.description, ...end), panel);
}

const sections = (page: Page, options: Options) =>
  page.sections.flatMap((s) => [s.title ? h("h2", {}, s.title) : null, ...s.rows.map((r) => rowCard(r, options))]);

async function draw(page: Page) {
  if (page.id === "lexicon") return packsPage(content);
  if (page.id === "about") return aboutPage(content);
  const options = await api.options();
  content.replaceChildren(h("section", {}, h("h1", {}, page.title), ...sections(page, options)));
}

const current = () => pages.find((p) => `#${p.id}` === location.hash) ?? pages[0]!;

/** 換到網址指的那一頁；`row` 是搜尋選到的項目，捲過去並閃一下。 */
async function navigate(row?: string) {
  const page = current();
  for (const [id, link] of links) {
    if (id === page.id) link.setAttribute("aria-current", "page");
    else link.removeAttribute("aria-current");
  }
  await attempt(() => draw(page));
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

function results(query: string) {
  const found = pages.flatMap((page) =>
    page.sections
      .flatMap((s) => s.rows)
      .filter((row) => `${row.title}${row.description}${row.caution ?? ""}${page.title}`.toLowerCase().includes(query.toLowerCase()))
      .map((row) => ({ page, row })),
  );
  const open = (page: Page, row: Row) => {
    search.value = "";
    if (current() === page) void navigate(row.id);
    else {
      pendingRow = row.id;
      location.hash = page.id;
    }
  };
  content.replaceChildren(
    h(
      "section",
      {},
      h("h1", {}, "搜尋結果"),
      h("p", { class: "sub", role: "status" }, found.length > 0 ? `${found.length} 個項目` : `找不到「${query}」`),
      ...found.map(({ page, row }) =>
        h(
          "div",
          { class: "card" },
          head(
            row.icon,
            titleOf(row),
            row.description,
            h(
              "button",
              { type: "button", class: "btn", "aria-label": `到${page.title}的${row.title}`, onclick: () => open(page, row) },
              `到「${page.title}」`,
            ),
          ),
        ),
      ),
    ),
  );
}

const closeNav = () => {
  if (nav.matches(":popover-open")) nav.hidePopover();
};

let pendingRow: string | undefined;
addEventListener("hashchange", () => {
  const row = pendingRow;
  pendingRow = undefined;
  search.value = "";
  closeNav();
  void navigate(row);
});
nav.addEventListener("click", (e) => {
  // 點目前這一頁不會觸發 hashchange，但可能正在看搜尋結果。
  const link = (e.target as Element).closest("a");
  if (link?.hash === location.hash) {
    search.value = "";
    closeNav();
    void navigate();
  }
});
search.addEventListener("input", () => {
  const query = search.value.trim();
  if (query) results(query);
  else void navigate();
});
search.addEventListener("keydown", (e) => {
  if (e.key === "Escape" && search.value) {
    e.preventDefault();
    search.value = "";
    void navigate();
  }
  if (e.key === "Enter" && !e.isComposing) {
    closeNav();
    content.querySelector<HTMLElement>(".card button")?.focus();
  }
});

if (!location.hash) history.replaceState(null, "", `#${pages[0]!.id}`);
void navigate();
