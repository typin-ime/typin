// 關於頁與 NOTICE 對話框（mockup `set-3k`、`set-3l`）。

import { api, type Subject } from "./api.js";
import { attempt, button, h, icon, toast } from "./ui.js";
import { when } from "./updates.js";

const NAME = "Typin 注音";
const KEYBOARD = "大千";

const promises: [string, string][] = [
  ["輸入法引擎完全不連網，沒有任何遙測", "你打的字只在這台電腦上處理"],
  ["游標前的文字只用來選字，不會存下來", "選完字就丟掉，不寫進任何檔案"],
];

const licenses: [title: string, from: string, license: string, subject: Subject][] = [
  ["輸入法程式", "本專案", "MIT 或 Apache-2.0", "program"],
  ["基礎詞庫", "由新酷音的詞庫衍生；你可以換成自己修改的版本", "LGPL-2.1", "dict"],
  ["詞頻", "由新酷音的雙詞頻資料衍生", "CC BY 4.0", "dict"],
  ["符號表", "本專案依 Unicode 標準編選", "MIT 或 Apache-2.0", "symbols"],
  ["表情符號與顏文字", "表情的名稱與關鍵字由 Unicode CLDR 衍生；顏文字由本專案編選", "Unicode-3.0", "emoji"],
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

export async function aboutPage(content: HTMLElement) {
  const [{ version, dictVersion }, { on, last }] = await Promise.all([api.about(), api.updates()]);
  const updating: [string, string][] = on
    ? [["更新程序只下載，不上傳", `每天檢查一次${last ? `，上次 ${when(new Date(last.checked))}` : ""}`]]
    : [];
  const dict = dictVersion ?? "不明";
  content.replaceChildren(
    h(
      "section",
      {},
      h("h1", {}, "關於"),
      h(
        "div",
        { class: "card", id: "row-version" },
        h(
          "div",
          { class: "head status" },
          h("img", { class: "logo", src: "logo.svg", alt: "" }),
          h(
            "div",
            { class: "tx" },
            h("div", { class: "t1" }, NAME),
            h("div", { class: "t2 samples" }, h("span", {}, `版本 ${version}`), h("span", {}, `基礎詞庫 ${dict}`), h("span", {}, `鍵盤配列 ${KEYBOARD}`)),
          ),
          h(
            "div",
            { class: "end" },
            button("複製版本資訊", () => copy(`${NAME} ${version}\n基礎詞庫 ${dict}\n鍵盤配列 ${KEYBOARD}`, "已複製版本資訊"), {}, 0xe8c8),
          ),
        ),
      ),
      h("h2", { id: "row-privacy" }, "隱私"),
      h(
        "ul",
        { class: "card promises" },
        ...[...promises, ...updating].map(([title, detail]) =>
          h(
            "li",
            {},
            icon(0xe73e),
            h("div", { class: "tx" }, h("div", { class: "t1" }, title), h("div", { class: "t2" }, detail)),
          ),
        ),
      ),
      h("h2", { id: "row-licenses" }, "授權與資料來源"),
      h(
        "ul",
        { class: "list lic" },
        ...licenses.map(([title, from, license, subject]) =>
          h(
            "li",
            {},
            h("div", { class: "tx" }, h("div", { class: "t1" }, title), h("div", { class: "t2" }, from)),
            h("span", { class: "tag" }, license),
            button("檢視", () => attempt(() => showNotice(title, subject)), { "aria-label": `檢視${title}的授權` }),
          ),
        ),
      ),
      h(
        "div",
        { class: "links" },
        button("開啟資料夾", () => attempt(() => api.open({ kind: "dataFolder" })), {}, 0xe838),
        button("原始碼", () => attempt(() => api.open({ kind: "source" })), {}, 0xe8a7),
        button("回報問題", () => attempt(() => api.open({ kind: "issues" })), {}, 0xe939),
      ),
    ),
  );
}
