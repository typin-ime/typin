// 每一頁有哪些選項。頁面照這裡畫，「尋找設定」也搜尋這裡。
//
// 只列現在能用的選項；還沒做好的功能不出現在畫面上（D17）。名稱用功能名詞，
// 白話的解釋寫在說明（D16）；之後要加的功能，名稱已經在 D16 定好。

import { api, type Layout, type Options } from "./api.js";
import { attempt, h, toggle } from "./ui.js";

export interface Row {
  id: string;
  icon: number;
  title: string;
  description: string;
  /** 詞庫、關於頁另外畫，那裡的項目沒有這個。 */
  control?: (options: Options) => HTMLElement;
}

export interface Section {
  title?: string;
  rows: Row[];
}

export type PageId = "typing" | "lexicon" | "about";

export interface Page {
  id: PageId;
  icon: number;
  title: string;
  sections: Section[];
}

const keys = (...parts: string[]) =>
  h("span", {}, ...parts.map((p) => (p === "–" ? p : h("kbd", {}, p))));

function layoutSelect(options: Options): HTMLElement {
  const select = h(
    "select",
    { "aria-label": "候選窗方向" },
    h("option", { value: "horizontal" }, "橫式"),
    h("option", { value: "vertical" }, "直式"),
  );
  select.value = options.candidateLayout;
  select.addEventListener("change", () =>
    attempt(async () => {
      const layout = select.value as Layout;
      try {
        await api.setCandidateLayout(layout);
        options.candidateLayout = layout;
      } finally {
        select.value = options.candidateLayout;
      }
    }),
  );
  return select;
}

/** 詞庫頁的項目；那一頁和搜尋都用這裡的字。 */
export const userDictRow: Row = {
  id: "user-dict",
  icon: 0xe8a5,
  title: "自訂詞",
  description: "以文字檔儲存，可直接編輯和備份",
};
export const importRow: Row = {
  id: "import",
  icon: 0xe8b5,
  title: "匯入主題詞庫",
  description: "任何文字檔或 CSV，一行一個詞；注音會自動標好，只請你確認破音字與罕用字",
};

export const pages: Page[] = [
  {
    id: "typing",
    icon: 0xe765,
    title: "輸入",
    sections: [
      {
        rows: [
          {
            id: "layout",
            icon: 0xe8a9,
            title: "候選窗方向",
            description: "橫式放不下時，自動改用直式",
            control: layoutSelect,
          },
          {
            id: "punctuation",
            icon: 0xe8d3,
            title: "半形標點",
            description: "？！：；（）改用半形，其他標點維持全形",
            control: (options) =>
              toggle("半形標點", options.halfwidthPunctuation, async (on) => {
                await api.setHalfwidthPunctuation(on);
                options.halfwidthPunctuation = on;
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
            description: "漏打聲調時，依整句判斷最可能的字",
            control: (options) =>
              toggle("自動補聲調", options.toneGuessing, async (on) => {
                await api.setToneGuessing(on);
                options.toneGuessing = on;
              }),
          },
        ],
      },
      {
        title: "快捷鍵",
        rows: [
          {
            id: "demote",
            icon: 0xe74d,
            title: "移除候選",
            description: "在候選窗中刪除自訂詞，或隱藏其他詞",
            control: () => keys("Shift", "Delete"),
          },
          {
            id: "add",
            icon: 0xe710,
            title: "新增自訂詞",
            description: "將游標前 2 到 9 個字存成自訂詞",
            control: () => keys("Ctrl", "2", "–", "9"),
          },
        ],
      },
    ],
  },
  {
    id: "lexicon",
    icon: 0xe8f1,
    title: "詞庫",
    sections: [{ rows: [userDictRow, importRow] }],
  },
  {
    id: "about",
    icon: 0xe946,
    title: "關於",
    sections: [
      {
        rows: [
          { id: "version", icon: 0xe946, title: "版本", description: "程式、基礎詞庫與鍵盤配列" },
          { id: "privacy", icon: 0xe72e, title: "隱私", description: "不連網、沒有遙測" },
          { id: "licenses", icon: 0xe8a5, title: "授權與資料來源", description: "程式、詞庫與符號表的授權" },
        ],
      },
    ],
  },
];
