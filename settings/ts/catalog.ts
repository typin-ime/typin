// 每一頁有哪些選項。頁面照這裡畫，「尋找設定」也搜尋這裡。
//
// 還沒做好的功能沒有 `control`，畫面上寫「尚未提供」，不放按了沒反應的開關；
// 做好時在這裡加上 `control` 就好。

import { api, type Layout, type Options } from "./api.js";
import { attempt, button, h, toggle } from "./ui.js";

export interface Row {
  id: string;
  icon: number;
  title: string;
  description: string;
  control?: (options: Options) => HTMLElement;
}

export interface Section {
  title?: string;
  rows: Row[];
}

export type PageId = "typing" | "learned" | "packs" | "extras" | "update" | "about";

export interface Page {
  id: PageId;
  icon: number;
  title: string;
  /** 只列在搜尋裡的字；主題詞庫、更新、關於頁另外畫。 */
  sections: Section[];
}

const keys = (...parts: string[]) =>
  h("span", {}, ...parts.map((p) => (p === "–" ? p : h("kbd", {}, p))));

function layoutSelect(options: Options): HTMLElement {
  const select = h(
    "select",
    { "aria-label": "候選窗排列" },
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

export const pages: Page[] = [
  {
    id: "typing",
    icon: 0xe765,
    title: "打字",
    sections: [
      {
        rows: [
          {
            id: "keyboard",
            icon: 0xe765,
            title: "鍵盤配列",
            description: "注音符號在鍵盤上的位置；目前只有大千",
            control: () => h("span", {}, "大千"),
          },
          {
            id: "layout",
            icon: 0xe8a9,
            title: "候選窗排列",
            description: "字放大後橫式放不下時，會自動改成直式",
            control: layoutSelect,
          },
          {
            id: "punctuation",
            icon: 0xe8d3,
            title: "半形標點",
            description: "中文模式的 ？！：；（） 改出半形；，。、「」—～ 維持全形",
            control: (options) =>
              toggle("半形標點", options.halfwidthPunctuation, async (on) => {
                await api.setHalfwidthPunctuation(on);
                options.halfwidthPunctuation = on;
              }),
          },
        ],
      },
      {
        title: "打錯也不痛",
        rows: [
          { id: "toneless", icon: 0xe8d2, title: "沒打聲調也猜得到", description: "漏打聲調時，依整句判斷最可能的字" },
          { id: "neighbour", icon: 0xe961, title: "按到隔壁鍵也猜得到", description: "只在原本的讀音明顯不合理時才介入" },
          { id: "fuzzy", icon: 0xe8ab, title: "模糊音", description: "把容易混淆的音當成同一個音，例如ㄣ與ㄥ、ㄓ與ㄗ" },
        ],
      },
      {
        title: "中英文",
        rows: [
          {
            id: "mixed",
            icon: 0xe8c1,
            title: "自動偵測中英混打",
            description: "打 iPhone、程式碼時不必按 Shift 切換；偶爾會把注音誤判成英文",
          },
        ],
      },
      {
        title: "快捷鍵",
        rows: [
          { id: "reconvert", icon: 0xe72c, title: "重新轉換", description: "把選取的字或剛送出的字放回組字區重新選字" },
          {
            id: "demote",
            icon: 0xe74d,
            title: "不要這個候選",
            description: "候選窗開著時，刪掉你加的詞；其他的詞不再出現",
            control: () => keys("Shift", "Delete"),
          },
          {
            id: "add",
            icon: 0xe710,
            title: "加詞",
            description: "把游標前的 2 到 9 個字加成你的詞",
            control: () => keys("Ctrl", "2", "–", "9"),
          },
        ],
      },
    ],
  },
  {
    id: "learned",
    icon: 0xe7be,
    title: "學到了什麼",
    sections: [
      {
        rows: [
          { id: "preferences", icon: 0xe7be, title: "學到的偏好", description: "看輸入法記住了什麼，單筆刪除或全部忘記" },
          {
            id: "user-dict",
            icon: 0xe8a5,
            title: "你加的詞",
            description: "用 Ctrl＋數字加的詞，存成文字檔；可以直接編輯、備份，存檔後立刻生效",
            control: () => button("開啟檔案", () => attempt(() => api.open({ kind: "userDict" }))),
          },
        ],
      },
      {
        title: "備份與搬家",
        rows: [
          {
            id: "migrate",
            icon: 0xe8b5,
            title: "從其他輸入法匯入",
            description: "新酷音、小麥注音、威注音、微軟注音的使用者詞庫",
          },
        ],
      },
    ],
  },
  {
    id: "packs",
    icon: 0xe8f1,
    title: "主題詞庫",
    sections: [
      {
        rows: [
          {
            id: "import",
            icon: 0xe8b5,
            title: "匯入主題詞庫",
            description: "任何文字檔或 CSV，一行一個詞；注音會自動標好，只請你確認破音字與罕用字",
          },
        ],
      },
    ],
  },
  {
    id: "extras",
    icon: 0xe945,
    title: "小功能",
    sections: [
      {
        rows: [
          { id: "numerals", icon: 0xe8ef, title: "數字轉國字大寫", description: "1234 變成 壹仟貳佰參拾肆" },
          { id: "dates", icon: 0xe787, title: "日期與民國年", description: "打「今天」就有西元與民國年的日期" },
          { id: "emoji", icon: 0xe76e, title: "表情符號與顏文字", description: "打「笑」找到 😂 (≧▽≦)" },
          { id: "readings", icon: 0xe82d, title: "讀音查詢", description: "選取一個字，看它的注音與所有破音" },
          { id: "abbreviations", icon: 0xe8c8, title: "縮寫", description: "打出關鍵詞時，候選裡會出現你設定的長文字" },
          { id: "glyphs", icon: 0xe8d2, title: "字形偏好", description: "送出時統一用字，例如台／臺、裡／裏" },
        ],
      },
    ],
  },
  {
    id: "update",
    icon: 0xe895,
    title: "更新",
    sections: [
      {
        rows: [
          {
            id: "updater",
            icon: 0xe895,
            title: "自動取得新詞與模型",
            description: "只下載，永遠不上傳任何東西；下載的檔案驗證簽章後才會載入",
          },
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
          { id: "version", icon: 0xe946, title: "版本", description: "程式與基礎詞庫的版本" },
          { id: "privacy", icon: 0xe72e, title: "隱私", description: "不連網、沒有遙測" },
          { id: "licenses", icon: 0xe8a5, title: "授權與資料來源", description: "程式、詞庫與符號表的授權" },
        ],
      },
    ],
  },
];
