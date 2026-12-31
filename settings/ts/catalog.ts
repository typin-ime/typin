// 每一頁有哪些選項。頁面照這裡畫，「尋找設定」也搜尋這裡。
//
// 只列現在能用的選項；還沒做好的功能不出現在畫面上（D17）。名稱用功能名詞，
// 白話的解釋寫在說明（D16）；之後要加的功能，名稱已經在 D16 定好。

import { api, type Options } from "./api.js";
import { glyphsControl } from "./glyphs.js";
import { quickPhrasesControl } from "./phrases.js";
import { fixedKeysControl, shortcutControl } from "./shortcuts.js";
import { attempt, expander, h, message, toast, toggle, type Icon } from "./ui.js";

export interface Row {
  id: string;
  icon: Icon;
  title: string;
  /** `{symbols}` 這類是目前的快捷鍵。 */
  description: string;
  /** 打開的副作用，收在標題旁的提示裡。 */
  caution?: string;
  /** 自訂、詞庫、更新、關於頁另外畫，那裡的項目沒有這個。 */
  control?: (options: Options) => HTMLElement | Expandable;
}

/** 可以展開的控制項：`end` 在標題右邊，`panel` 在下面。 */
export interface Expandable {
  end: HTMLElement[];
  panel: HTMLElement;
}

export interface Section {
  title?: string;
  rows: Row[];
}

export type PageId = "typing" | "customize" | "lexicon" | "learned" | "updates" | "about";

export interface Page {
  id: PageId;
  icon: number;
  title: string;
  sections: Section[];
}

/** 工作列圖示的款式；`id` 和 Rust 端的 `TaskbarIcon::id` 相同。 */
const taskbarIcons: { id: string; name: string; picture: () => HTMLElement }[] = [
  { id: "zhuyin", name: "注音", picture: () => h("span", { class: "pic", "aria-hidden": "true" }, "ㄅ") },
  { id: "tone-face", name: "聲調臉", picture: () => h("img", { class: "pic", src: "icon-tone-face.svg", alt: "" }) },
];

function taskbarIconSelect(options: Options): HTMLElement {
  const select = h(
    "select",
    { "aria-label": "工作列圖示" },
    // 收起時顯示選中的那一項，連同圖示。
    h("button", {}, document.createElement("selectedcontent")),
    ...taskbarIcons.map(({ id, name, picture }) => h("option", { value: id }, picture(), name)),
  );
  select.value = options.taskbarIcon;
  select.addEventListener("change", () =>
    attempt(async () => {
      const id = select.value;
      try {
        const shown = await api.setTaskbarIcon(id);
        options.taskbarIcon = id;
        if (!shown) toast("已變更。切換到別的輸入法再切回來，就會看到新圖示");
      } finally {
        select.value = options.taskbarIcon;
      }
    }),
  );
  return select;
}

/** 每一組模糊音的例字，看到就知道自己會不會混。 */
const examples: Record<string, string> = {
  ㄣㄥ: "陳、程",
  ㄢㄤ: "班、幫",
  ㄓㄗ: "找、早",
  ㄔㄘ: "超、操",
  ㄕㄙ: "少、掃",
  ㄈㄏ: "飛、灰",
  ㄌㄋ: "藍、南",
};

/** 模糊音：開關，加上每一組各自的勾選。打開才展開；關閉時按箭頭仍看得到有哪些音（D18）。 */
function fuzzyControl(options: Options): Expandable {
  const pairs = h("fieldset", { class: "checks", "aria-label": "模糊音的組別", disabled: !options.fuzzySounds });
  for (const pair of options.fuzzyPairs) {
    const [a, b] = pair.sounds;
    const example = examples[a + b];
    const input = h("input", { type: "checkbox", "aria-label": `${a}與${b}${example ? `，例如${example}` : ""}` });
    input.checked = pair.on;
    input.addEventListener("change", async () => {
      pair.on = input.checked;
      try {
        await api.setFuzzyPairs(options.fuzzyPairs.map((p) => p.on));
      } catch (e) {
        pair.on = input.checked = !pair.on;
        toast(message(e));
      }
    });
    pairs.append(h("label", {}, input, h("span", { class: "pair" }, `${a} ${b}`), example && h("span", { class: "eg" }, example)));
  }
  const panel = h("div", { class: "panel" }, pairs);
  const more = expander("模糊音", panel, options.fuzzySounds, () => {});
  const control = toggle("模糊音", options.fuzzySounds, async (on) => {
    await api.setFuzzySounds(on);
    options.fuzzySounds = on;
    pairs.disabled = !on;
    if (panel.hidden === on) more.click();
  });
  return { end: [control, more], panel };
}

/** 詞庫頁的項目；那一頁和搜尋都用這裡的字。 */
export const userDictRow: Row = {
  id: "user-dict",
  icon: 0xe8a5,
  title: "自訂詞",
  description: "你自己加的詞",
};
export const importRow: Row = {
  id: "import",
  icon: 0xe8b5,
  title: "匯入主題詞庫",
  description: "你的詞彙清單，或其他輸入法的詞庫檔",
};

/** 學習紀錄頁最底下那一列；那一頁和搜尋都用這裡的字。 */
export const forgetAllRow: Row = {
  id: "learned-forget-all",
  icon: 0xe74d,
  title: "忘記全部",
  description: "清除所有學習紀錄，自訂詞會保留",
};

/** 自訂頁的項目；那一頁和搜尋都用這裡的字。 */
export const lookRows = {
  presets: { id: "look-presets", icon: 0xe771, title: "現成樣式", description: "搭配好的候選窗外觀" },
  background: { id: "look-background", icon: 0xe790, title: "背景", description: "候選窗的顏色、圖案，或匯入圖片" },
  border: { id: "look-border", icon: 0xe8b9, title: "邊框", description: "候選窗的細線、粗線、雙線或郵票齒孔" },
  layout: { id: "layout", icon: 0xe8a9, title: "候選窗方向", description: "橫式放不下時，自動改用直式" },
  font: { id: "look-font", icon: 0xe8d2, title: "字型", description: "只列出有繁體中文字的字型" },
  size: { id: "look-size", icon: 0xe8e9, title: "字的大小", description: "候選窗裡的字" },
  spacing: { id: "look-spacing", icon: 0xe14c, title: "疏密", description: "候選之間的距離" },
  selection: { id: "look-selection", icon: 0xe762, title: "選取的樣式", description: "標出目前選到哪個候選" },
} satisfies Record<string, Row>;

export const pages: Page[] = [
  {
    id: "typing",
    icon: 0xe765,
    title: "輸入",
    sections: [
      {
        rows: [
          {
            id: "taskbar-icon",
            icon: 0xe7f4,
            title: "工作列圖示",
            description: "工作列右側顯示的圖示",
            control: taskbarIconSelect,
          },
          {
            id: "punctuation",
            icon: 0xe8d3,
            title: "半形標點",
            description: "？！：；（）改用半形",
            control: (options) =>
              toggle("半形標點", options.halfwidthPunctuation, async (on) => {
                await api.setHalfwidthPunctuation(on);
                options.halfwidthPunctuation = on;
              }),
          },
          {
            id: "ctrl-punctuation",
            icon: 0xe92e,
            title: "Ctrl 標點",
            description: "按 Ctrl 加逗號或句號鍵，也能打出「，」「。」",
            caution: "中文模式下，程式收不到這兩個快捷鍵",
            control: (options) =>
              toggle("Ctrl 標點", options.ctrlPunctuation, async (on) => {
                await api.setCtrlPunctuation(on);
                options.ctrlPunctuation = on;
              }),
          },
        ],
      },
      {
        title: "容錯",
        rows: [
          {
            id: "tones",
            icon: 0xe8d2,
            title: "自動補聲調",
            description: "沒打聲調時，依整句選字",
            control: (options) =>
              toggle("自動補聲調", options.toneGuessing, async (on) => {
                await api.setToneGuessing(on);
                options.toneGuessing = on;
              }),
          },
          {
            id: "keys",
            icon: 0xe765,
            title: "鄰鍵容錯",
            description: "按到隔壁鍵、整句不通順時，自動修正",
            control: (options) =>
              toggle("鄰鍵容錯", options.neighbouringKeys, async (on) => {
                await api.setNeighbouringKeys(on);
                options.neighbouringKeys = on;
              }),
          },
          {
            id: "fuzzy",
            icon: 0xe8c1,
            title: "模糊音",
            description: "ㄣㄥ、ㄓㄗ 等容易混淆的音，打哪個都可以",
            caution: "可能降低選字準確度",
            control: fuzzyControl,
          },
        ],
      },
      {
        title: "中英文",
        rows: [
          {
            id: "mixed-english",
            icon: ["ㄅ", "A"],
            title: "中英混打",
            description: "不用切換，直接打英文",
            caution: "可能把注音誤判成英文",
            control: (options) =>
              toggle("中英混打", options.mixedEnglish, async (on) => {
                await api.setMixedEnglish(on);
                options.mixedEnglish = on;
              }),
          },
        ],
      },
      {
        title: "特殊輸入",
        rows: [
          {
            id: "numerals",
            icon: 0xe8ef,
            title: "數字轉國字大寫",
            description: "選取 1234 按 {reconvert}，換成壹仟貳佰參拾肆",
            control: (options) =>
              toggle("數字轉國字大寫", options.numerals, async (on) => {
                await api.setNumerals(on);
                options.numerals = on;
              }),
          },
          {
            id: "dates",
            icon: 0xe787,
            title: "日期與民國年",
            description: "打「今天」，選字時可以選日期",
            control: (options) =>
              toggle("日期與民國年", options.dates, async (on) => {
                await api.setDates(on);
                options.dates = on;
              }),
          },
          {
            id: "emoji",
            icon: 0xe76e,
            title: "表情符號與顏文字",
            description: "選字時按 {symbols}，例如「笑」可以換成 😂",
            control: (options) =>
              toggle("表情符號與顏文字", options.emoji, async (on) => {
                await api.setEmoji(on);
                options.emoji = on;
              }),
          },
          {
            id: "reading-lookup",
            icon: 0xe82d,
            title: "讀音查詢",
            description: "選取一個字按 {reconvert}，列出所有讀音",
            control: (options) =>
              toggle("讀音查詢", options.readingLookup, async (on) => {
                await api.setReadingLookup(on);
                options.readingLookup = on;
              }),
          },
          {
            id: "quick-phrases",
            icon: 0xe8c8,
            title: "快速片語",
            description: "打出關鍵詞時，候選裡會出現你設定的長文字",
            control: quickPhrasesControl,
          },
          {
            id: "glyphs",
            icon: 0xe8d2,
            title: "字形偏好",
            description: "同一個字有兩種寫法時，統一用其中一種",
            control: glyphsControl,
          },
        ],
      },
      {
        title: "快捷鍵",
        rows: [
          {
            id: "reconvert",
            icon: 0xe72c,
            title: "重新轉換",
            description: "重新選已經送出的字",
            control: (options) => shortcutControl(options, "reconvert", "重新轉換"),
          },
          {
            id: "demote",
            icon: 0xe74d,
            title: "別再這樣選",
            description: "選字時，把不要的詞往後排；再按一次復原",
            control: (options) => shortcutControl(options, "reject", "別再這樣選"),
          },
          {
            id: "add",
            icon: 0xe710,
            title: "新增自訂詞",
            description: "打字時，把游標前的 2 到 9 個字存成詞",
            control: (options) => shortcutControl(options, "addPhrase", "新增自訂詞", " + 2～9"),
          },
          {
            id: "symbols",
            icon: 0xe76e,
            title: "符號表與表情",
            description: "打開符號表；選字時改為找表情",
            control: (options) => shortcutControl(options, "symbols", "符號表與表情"),
          },
          {
            id: "fixed-keys",
            icon: 0xe765,
            title: "其他按鍵",
            description: "固定的按鍵，不能更改",
            control: () => fixedKeysControl("其他按鍵"),
          },
        ],
      },
    ],
  },
  {
    id: "customize",
    icon: 0xe771,
    title: "自訂",
    sections: [{ rows: Object.values(lookRows) }],
  },
  {
    id: "lexicon",
    icon: 0xe8f1,
    title: "詞庫",
    sections: [{ rows: [userDictRow, importRow] }],
  },
  {
    id: "learned",
    icon: 0xe7be,
    title: "學習紀錄",
    sections: [
      {
        rows: [
          {
            id: "learned-preferences",
            icon: 0xe7be,
            title: "學到的偏好",
            description: "手動選字與送出時記住的詞彙偏好，可單筆忘記",
          },
          {
            id: "learned-rejected",
            icon: 0xe7a7,
            title: "不再優先",
            description: "在候選窗按「別再這樣選」壓低的候選，可復原或設為完全不出現",
          },
          forgetAllRow,
        ],
      },
    ],
  },
  {
    id: "updates",
    icon: 0xe895,
    title: "更新",
    sections: [
      {
        rows: [
          { id: "auto-update", icon: 0xe895, title: "自動更新", description: "每天下載新的詞庫與模型，預設關閉" },
          { id: "model", icon: 0xe950, title: "選字模型", description: "模型的版本，以及有沒有載入" },
        ],
      },
    ],
  },
  {
    id: "about",
    icon: 0xe946,
    title: "關於",
    sections: [
      {
        rows: [
          { id: "version", icon: 0xe946, title: "版本", description: "目前的版本，也可以回報問題" },
          { id: "privacy", icon: 0xe72e, title: "隱私", description: "你打的字只留在這台電腦" },
          { id: "licenses", icon: 0xe8a5, title: "授權與資料來源", description: "程式、模型、詞庫、符號表與表情資料的授權" },
        ],
      },
    ],
  },
];
