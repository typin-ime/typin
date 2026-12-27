// 關於頁與 NOTICE 對話框（mockup `set-3k`、`set-3l`）。

import { api, type Subject } from "./api.js";
import { attempt, button, expander, h, head, icon, toast } from "./ui.js";
import { when } from "./updates.js";

const NAME = "Typin";
/** 圖示、標題、說明，右邊可以有按鈕。 */
type Fact = [code: number, title: string, detail: string, ...end: HTMLElement[]];

const licenses: [title: string, from: string, license: string, subject: Subject][] = [
  ["輸入法程式", "Typin", "MIT 或 Apache-2.0", "program"],
  ["選字模型", "Typin 自行訓練", "Apache-2.0", "model"],
  ["基礎詞庫與詞頻", "由新酷音的資料衍生，可以換成自己修改的版本", "LGPL-2.1、CC BY 4.0", "dict"],
  ["符號表", "依 Unicode 標準編選", "MIT 或 Apache-2.0", "symbols"],
  ["表情符號與顏文字", "名稱與關鍵字由 Unicode CLDR 衍生", "Unicode-3.0", "emoji"],
];
async function showNotice(title: string, subject: Subject) {
  const { file, text } = await api.notice(subject);
  const dialog = document.getElementById("notice") as HTMLDialogElement;
  document.getElementById("notice-title")!.textContent = `${title}的授權與出處`;
  document.getElementById("notice-file")!.textContent = file;
  const body = document.getElementById("notice-text")!;
  body.textContent = text;
  document.getElementById("notice-copy")!.onclick = () => copy(text, "已複製全文");
  dialog.showModal();
  body.scrollTop = 0;
}

const copy = (text: string, done: string) =>
  attempt(async () => {
    await navigator.clipboard.writeText(text);
    toast(done);
  });

/** 標誌。直接畫在頁面上，點一下才能眨眼。 */
function logo() {
  const svg = (tag: string, attributes: Record<string, string>, ...children: Element[]) => {
    const el = document.createElementNS("http://www.w3.org/2000/svg", tag);
    for (const [name, value] of Object.entries(attributes)) el.setAttribute(name, value);
    el.append(...children);
    return el;
  };
  const line = (d: string, name = "") => svg("path", { class: `line ${name}`, d });
  const face = svg(
    "svg",
    { class: "logo", viewBox: "0 0 256 256", "aria-hidden": "true" },
    svg("path", { class: "skin", d: "M84 0H172C232 0 256 24 256 84V172C256 232 232 256 172 256H84C24 256 0 232 0 172V84C0 24 24 0 84 0Z" }),
    line("M48 124 80 96"),
    line("M176 96 208 124", "eye"),
    line("M98 142 128 170 158 142"),
  );
  face.addEventListener("click", () => face.classList.add("wink"));
  face.addEventListener("animationend", () => face.classList.remove("wink"));
  return face;
}

let licensesOpen = false;

export async function aboutPage(content: HTMLElement) {
  const [{ version, dictVersion, modelVersion }, { on, last }] = await Promise.all([api.about(), api.updates()]);
  const info = `${NAME} ${version}\n詞庫來源版本 ${dictVersion ?? "不明"}\n選字模型版本 ${modelVersion ?? "不明"}`;
  const learned = button("學習紀錄", () => {
    location.hash = "learned";
  });
  const facts: Fact[] = [
    [0xf384, "輸入法不連網", "沒有帳號，也不收集使用資料"],
    [0xe8d2, "游標前的文字不會存下來", "只在選字時讀取，用完就丟掉"],
    [0xe7be, "學到的詞只存在這台電腦", "用來記住你的習慣，隨時可以刪除", learned],
  ];
  if (on) {
    facts.push([0xe895, "自動更新只下載，不上傳", `每天檢查一次${last ? `，上次 ${when(new Date(last.checked))}` : ""}`]);
  }

  const panel = h(
    "div",
    { class: "panel" },
    h(
      "ul",
      { class: "lic" },
      ...licenses.map(([title, from, license, subject]) =>
        h(
          "li",
          {},
          h("div", { class: "tx" }, h("div", { class: "t1" }, title), h("div", { class: "t2" }, from)),
          h(
            "div",
            { class: "end" },
            h("span", { class: "license" }, license),
            button("檢視", () => attempt(() => showNotice(title, subject)), { "aria-label": `檢視${title}的授權` }),
          ),
        ),
      ),
    ),
    button("開啟資料夾", () => attempt(() => api.open({ kind: "dataFolder" })), {}, 0xe838),
  );

  content.replaceChildren(
    h(
      "section",
      {},
      h(
        "div",
        { class: "hero", id: "row-version" },
        logo(),
        h(
          "div",
          { class: "tx" },
          h("h1", {}, NAME),
          h(
            "div",
            { class: "version" },
            `版本 ${version}`,
            h(
              "button",
              { type: "button", class: "btn icon", "aria-label": "複製版本資訊", title: "複製版本資訊", onclick: () => copy(info, "已複製版本資訊") },
              icon(0xe8c8),
            ),
          ),
        ),
        h(
          "div",
          { class: "actions" },
          button("回報問題", () => attempt(() => api.open({ kind: "issues" })), {}, 0xe939),
          button("原始碼", () => attempt(() => api.open({ kind: "source" })), {}, 0xe8a7),
        ),
      ),
      h("h2", { id: "row-privacy" }, "你打的字只留在這台電腦"),
      h("ul", { class: "card facts" }, ...facts.map((fact) => h("li", {}, head(...fact)))),
      h(
        "div",
        { class: "card licenses", id: "row-licenses" },
        head(
          0xe8a5,
          "授權與資料來源",
          "Typin 是開源軟體，也用了其他開源專案的資料",
          expander("授權與資料來源", panel, licensesOpen, (open) => {
            licensesOpen = open;
          }),
        ),
        panel,
      ),
    ),
  );
}