// 確認注音（mockup `set-3e`）：每個疑問字都已預選最可能的讀音，不看也能直接匯入。

import { api, type Changed, type ConfirmError, type PendingWord, type Preview } from "./api.js";
import { attempt, button, count, h, message, toast, toggle } from "./ui.js";

/** 大千配列的注音符號：在注音欄裡用英文模式也能直接打注音。 */
const DAQIAN = new Map(
  [
    ["1qaz2wsxedcrfv5tgbyhn", "ㄅㄆㄇㄈㄉㄊㄋㄌㄍㄎㄏㄐㄑㄒㄓㄔㄕㄖㄗㄘㄙ"],
    ["ujm8ik,9ol.0p;/-", "ㄧㄨㄩㄚㄛㄜㄝㄞㄟㄠㄡㄢㄣㄤㄥㄦ"],
    ["6347", "ˊˇˋ˙"],
  ].flatMap(([keys, symbols]) => [...keys!].map((k, i) => [k, [...symbols!][i]!] as const)),
);

interface Question {
  element: HTMLElement;
  reading: () => string;
  fail: (text: string) => void;
}

let group = 0;

/** 一組單選的讀音。`full` 時每個選項寫出整個詞的讀音，疑問的字加底線。 */
function chips(word: PendingWord, doubt: PendingWord["doubts"][number], full: boolean) {
  const char = [...word.text][doubt.index]!;
  const name = `reading-${group++}`;
  const inputs: HTMLInputElement[] = [];
  const labels = doubt.readings.map((reading, i) => {
    const input = h("input", { type: "radio", name, value: reading, checked: i === 0 });
    inputs.push(input);
    const mark = h("span", { class: "hl" }, reading);
    const text = full
      ? word.syllables.flatMap((s, j) => [j > 0 ? " " : "", j === doubt.index ? mark : s])
      : [mark];
    return h("label", { class: "chip" }, input, h("span", {}, ...text));
  });
  return {
    element: h(
      "div",
      { class: "chips", role: "radiogroup", "aria-label": `${word.text}的「${char}」怎麼念` },
      !full && h("span", { class: "which" }, `「${char}」`),
      ...labels,
    ),
    value: () => inputs.find((i) => i.checked)?.value ?? doubt.readings[0]!,
  };
}

function textField(word: PendingWord): Question {
  const id = `zhuyin-${group++}`;
  const chars = [...word.text];
  const unsure = word.doubts.map((d) => `「${chars[d.index]}」`).join("");
  const hint = h("span", { class: "hint", id }, `${unsure}沒有把握，可以直接改`);
  const input = h("input", {
    class: "input zhuyin",
    type: "text",
    value: word.syllables.join(" "),
    "aria-label": `${word.text}的注音`,
    "aria-describedby": id,
    autocomplete: "off",
    spellcheck: "false",
  });
  input.addEventListener("beforeinput", (e) => {
    const symbol = e.inputType === "insertText" && !e.isComposing && DAQIAN.get(e.data?.toLowerCase() ?? "");
    if (!symbol) return;
    e.preventDefault();
    input.setRangeText(symbol, input.selectionStart ?? 0, input.selectionEnd ?? 0, "end");
    input.dispatchEvent(new Event("input"));
  });
  input.addEventListener("input", () => {
    input.removeAttribute("aria-invalid");
    hint.className = "hint";
    hint.textContent = "英文模式下直接按注音鍵就能打；音和音之間空一格";
  });
  return {
    element: h("div", { class: "chips" }, input, hint),
    reading: () => input.value,
    fail: (text) => {
      input.setAttribute("aria-invalid", "true");
      hint.className = "error";
      hint.textContent = text;
      input.focus();
    },
  };
}

function question(word: PendingWord): Question {
  // 有罕用字時讀音可能不在選項裡，給整個詞的注音欄。
  if (word.doubts.some((d) => d.rare)) return textField(word);
  const full = word.doubts.length === 1;
  const groups = word.doubts.map((d) => ({ index: d.index, ...chips(word, d, full) }));
  return {
    element: h("div", { class: "choices" }, ...groups.map((g) => g.element)),
    reading: () => {
      const syllables = [...word.syllables];
      for (const g of groups) syllables[g.index] = g.value();
      return syllables.join(" ");
    },
    fail: (text) => toast(`${word.text}：${text}`),
  };
}

const sum = (n: number, label: string, todo = false) =>
  h("div", { class: todo ? "card todo" : "card" }, h("span", { class: "big" }, count(n)), h("span", { class: "t2" }, label));

/** 沒有匯入的詞與原因，收合起來只露出數量。 */
function leftOut(preview: Preview): HTMLElement | null {
  const items = [
    ...preview.unreadable.map(([word, chars]) => `${word}　查不到「${chars}」怎麼念`),
    ...preview.skipped.map((word) => `${word}　不是 2 到 10 個漢字`),
  ];
  if (items.length === 0) return null;
  return h(
    "details",
    {},
    h("summary", {}, `${count(items.length)} 個不會匯入`),
    h("ul", {}, ...items.map((text) => h("li", {}, text))),
  );
}

export interface Confirmation {
  /** 重新確認現有的主題詞庫，而不是新的匯入。 */
  reviewing: boolean;
  done: (changed: Changed) => void;
  cancelled: () => void;
  /** 換了 CSV 的欄位，要重畫整頁。 */
  replaced: (preview: Preview) => void;
}

export function confirmView(preview: Preview, on: Confirmation): HTMLElement {
  const questions = preview.pending.map(question);
  const pending = preview.pending.length;

  const columns =
    preview.columns.length > 0 &&
    h(
      "select",
      { id: "column" },
      ...preview.columns.map((name, i) =>
        h("option", { value: i, selected: i === preview.column }, name.trim() || `第 ${i + 1} 欄`),
      ),
    );
  if (columns) {
    columns.addEventListener("change", () =>
      attempt(async () => on.replaced(await api.chooseColumn(Number(columns.value), preview.header))),
    );
  }

  const submit = button(
    on.reviewing ? "儲存" : `匯入 ${count(preview.words)} 個詞`,
    async () => {
      submit.disabled = true;
      try {
        on.done(await api.confirmReadings(questions.map((q) => q.reading())));
      } catch (e) {
        const { index } = e as ConfirmError;
        const failed = typeof index === "number" ? questions[index] : undefined;
        if (failed) failed.fail(message(e));
        else toast(message(e));
      } finally {
        submit.disabled = false;
      }
    },
    { class: "btn primary", disabled: preview.words === 0 },
  );
  const cancel = button("取消", () => {
    void api.discardDraft();
    on.cancelled();
  });

  return h(
    "section",
    {},
    h("h1", { tabindex: -1 }, "確認注音"),
    h("p", { class: "sub" }, preview.title),
    columns &&
      h(
        "div",
        { class: "card" },
        h(
          "div",
          { class: "head" },
          h("label", { class: "tx", for: "column" }, "要匯入哪一欄"),
          h("div", { class: "end" }, columns),
        ),
        h(
          "div",
          { class: "panel" },
          h("div", { class: "tx" }, "第一列是欄名，不匯入"),
          toggle("第一列是欄名，不匯入", preview.header, async (header) =>
            on.replaced(await api.chooseColumn(preview.column, header)),
          ),
        ),
      ),
    h(
      "div",
      { class: "sums" },
      sum(preview.words, "個詞"),
      sum(preview.words - pending, on.reviewing ? "個不用確認" : "個已自動標好"),
      sum(pending, "個請你看一下", pending > 0),
    ),
    pending > 0 &&
      h(
        "div",
        { class: "list" },
        h("div", { class: "row th" }, h("span", {}, "詞"), h("span", {}, "讀音（底線是有疑問的字）")),
        ...preview.pending.map((word, i) =>
          h(
            "div",
            { class: "row" },
            h(
              "div",
              { class: "wd" },
              word.text,
              word.doubts.some((d) => !d.rare) && h("span", { class: "tag" }, "破音字"),
              word.doubts.some((d) => d.rare) && h("span", { class: "tag" }, "罕用字"),
            ),
            questions[i]!.element,
          ),
        ),
      ),
    h("div", { class: "foot" }, h("div", { class: "left" }, leftOut(preview)), cancel, submit),
  );
}
