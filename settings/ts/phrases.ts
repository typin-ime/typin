// 快速片語：開關，加上展開後就地增刪的清單（mockup `set-3g`）。

import { api, type Options, type QuickPhrase } from "./api.js";
import type { Expandable } from "./catalog.js";
import { attempt, button, expander, h, icon, message, toast, toggle } from "./ui.js";

/** 換頁再回來時照樣展開。 */
let expanded = false;

/** 多行的內容接成一行，後面註明行數。 */
function summary(content: string): string {
  const lines = content.split("\n");
  if (lines.length === 1) return content;
  return `${lines.join(" ")}（${lines.length === 2 ? "兩" : `${lines.length} `}行）`;
}

export function quickPhrasesControl(options: Options): Expandable {
  const list = h("ul", { class: "phrases", "aria-label": "快速片語" });
  const add = button("新增快速片語", () => edit(true), {}, 0xe710);
  const open = button("開啟檔案", () => attempt(() => api.open({ kind: "quickPhrases" })), {
    "aria-label": "開啟快速片語的檔案",
  });
  const actions = h("div", { class: "actions" }, add, open);

  const keyword = h("input", { class: "input", id: "phrase-keyword", autocomplete: "off", spellcheck: "false" });
  const content = h("textarea", { class: "input", id: "phrase-content", rows: 2, spellcheck: "false" });
  const problem = h("p", { class: "error", id: "phrase-problem", role: "alert" });
  const save = h("button", { class: "btn primary" }, "新增");
  const form = h(
    "form",
    { class: "phrase-form", "aria-label": "新增快速片語", hidden: true, onsubmit: (e) => { e.preventDefault(); void submit(); } },
    h("label", { for: "phrase-keyword" }, "關鍵詞"),
    keyword,
    h("label", { for: "phrase-content" }, "內容"),
    content,
    problem,
    h("div", { class: "actions" }, save, button("取消", () => edit(false))),
  );
  form.addEventListener("keydown", (e) => {
    // 選字時的 Esc 是給輸入法的。
    if (e.key === "Escape" && !e.isComposing) edit(false);
  });

  const edit = (on: boolean) => {
    form.hidden = !on;
    actions.hidden = on;
    problem.textContent = "";
    if (on) keyword.focus();
    else {
      form.reset();
      add.focus();
    }
  };
  const submit = async () => {
    save.disabled = true;
    try {
      const phrases = await api.addQuickPhrase(keyword.value, content.value);
      const added = keyword.value.trim();
      draw(phrases);
      edit(false);
      toast(`已新增。打「${added}」再按 ↓ 就會看到`);
    } catch (e) {
      problem.textContent = message(e);
    } finally {
      save.disabled = false;
    }
  };

  const remove = async (phrase: QuickPhrase) => {
    const { phrases, line } = await api.removeQuickPhrase(phrase.keyword, phrase.content);
    draw(phrases);
    add.focus();
    if (line === null) return;
    toast(`已刪除「${phrase.keyword}」的快速片語`, {
      label: "復原",
      run: () => void attempt(async () => draw(await api.addQuickPhrase(phrase.keyword, phrase.content, line))),
    });
  };
  const draw = (phrases: QuickPhrase[]) => {
    list.hidden = phrases.length === 0;
    list.replaceChildren(
      ...phrases.map((phrase) =>
        h(
          "li",
          {},
          h("span", { class: "wd" }, phrase.keyword),
          h("span", { class: "content" }, summary(phrase.content)),
          h(
            "button",
            {
              type: "button",
              class: "btn icon",
              "aria-label": `刪除「${phrase.keyword}」：${summary(phrase.content)}`,
              onclick: () => attempt(() => remove(phrase)),
            },
            icon(0xe74d),
          ),
        ),
      ),
    );
  };

  list.hidden = true;
  void attempt(async () => draw(await api.quickPhrases()));
  const panel = h("div", { class: "panel" }, list, form, actions);
  const control = toggle("快速片語", options.quickPhrases, async (on) => {
    await api.setQuickPhrases(on);
    options.quickPhrases = on;
  });
  const more = expander("快速片語", panel, expanded, (open) => {
    expanded = open;
  });
  return { end: [control, more], panel };
}
