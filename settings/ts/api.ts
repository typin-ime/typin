// Rust 端指令的型別（settings/src/*.rs）。畫面只透過這裡和系統打交道。

export type Layout = "horizontal" | "vertical";
export type ShortcutName = "reconvert" | "reject" | "addPhrase" | "symbols";

export interface ShortcutChoice {
  /** 登錄值的寫法，例如 `ctrl+shift+backspace`。 */
  value: string;
  /** 鍵帽上的字。 */
  keys: string[];
}

/** 目前的鍵，以及可以選的（包含目前的）。 */
export interface Shortcut extends ShortcutChoice {
  choices: ShortcutChoice[];
}

export type Shortcuts = Record<ShortcutName, Shortcut>;

export interface Options {
  candidateLayout: Layout;
  halfwidthPunctuation: boolean;
  ctrlPunctuation: boolean;
  toneGuessing: boolean;
  neighbouringKeys: boolean;
  fuzzySounds: boolean;
  fuzzyPairs: { sounds: [string, string]; on: boolean }[];
  mixedEnglish: boolean;
  readingLookup: boolean;
  numerals: boolean;
  dates: boolean;
  emoji: boolean;
  quickPhrases: boolean;
  shortcuts: Shortcuts;
}

/** 工作列上的三個圖示：內建圖示的名稱，或 `picture:` 加路徑。順序和 Rust 端相同。 */
export interface Icons {
  chinese: string;
  english: string;
  ime: string;
}

export interface IconState {
  icons: Icons;
  /** 匯入過的圖片，寫法同 {@link Icons}。 */
  pictures: string[];
  /** 工作列現在是不是深色。 */
  dark: boolean;
}

/** 候選窗的外觀，和 Rust 端 `ime_options::look::Look` 相同。 */
export interface Look {
  /** `system`、`#rrggbb`、圖案的名稱，或 `picture:` 加路徑。 */
  background: string;
  line: number;
  fade: number;
  border: string;
  selection: string;
  /** 空字串是系統字型。 */
  font: string;
  size: number;
  spacing: number;
}

export interface LookState {
  look: Look;
  /** 自己搭的那一套；還沒搭過是 `null`。 */
  own: Look | null;
  /** 匯入的圖片，寫法同 {@link Look.background}。 */
  picture: string | null;
  /** Windows 現在是不是深色模式。 */
  dark: boolean;
  /** 稿紙與鐵窗花的線條顏色。 */
  lines: [string[], string[]];
}

export interface LookPreview {
  look: Look;
  vertical: boolean;
  dark: boolean;
  /** 畫幾個候選。 */
  count: number;
  /** 一個 DIP 是幾個實際像素；放不進 `max` 時縮小。 */
  scale: number;
  /** 最寬與最高（實際像素），不含陰影。 */
  max: [number, number];
}

export interface QuickPhrase {
  keyword: string;
  content: string;
}

export interface GlyphPair {
  glyphs: [string, string];
  /** 例詞，`{}` 是這個字。 */
  examples: string;
  /** 統一用哪個字；不統一是 `null`。 */
  preferred: string | null;
}

export interface Pack {
  id: string;
  name: string;
  enabled: boolean;
  error: string | null;
  words: number;
  samples: string[];
  version: string;
  source: string;
  license: string;
  /** 在群組裡屬於哪一類。 */
  category: string;
}

/** 可以整組開關的一群小詞庫。 */
export interface Group {
  /** 開關與移除時用的；匯入的可以和官方的同名。 */
  id: string;
  name: string;
  /** 使用者自己匯入的；只有這種可以移除。 */
  imported: boolean;
  words: number;
  samples: string[];
  version: string;
  source: string;
  license: string;
  packs: Pack[];
}

export interface Packs {
  groups: Group[];
  /** 不屬於群組的。 */
  packs: Pack[];
  /** 這台電腦上有使用者詞庫、還沒匯入過的其他輸入法。 */
  otherImes: string[];
}

export interface Changed extends Packs {
  warning: string | null;
}

export interface Imported extends Changed {
  /** 主題詞庫的 id；分成小詞庫時是群組的。 */
  id: string;
  /** 分成幾個小詞庫；沒有分是 1。 */
  parts: number;
  words: number;
  /** 沒辦法匯入的詞有幾個。 */
  leftOut: number;
}

export interface About {
  version: string;
  dictVersion: string | null;
  modelVersion: string | null;
}

export interface Model {
  version: string | null;
  /** `asleep`：引擎還沒啟動；`unknown`：舊的引擎不會回答。 */
  state: "ready" | "loading" | "missing" | "asleep" | "unknown";
}

export interface LearnedItem {
  word: string;
  reading: string;
  contexts: string[];
  strength: number;
  score: number;
  picks: number;
  uses: number;
  daysAgo: number;
}

export interface LearnedView {
  preferences: LearnedItem[];
  rejected: LearnedItem[];
  customWords: number;
}

export interface LearnedChanged extends LearnedView {
  warning: string | null;
}

/** 上次檢查更新的結果，和 Rust 端 `ime_update::Outcome` 相同。 */
export type UpdateOutcome = "up-to-date" | "updated" | "offline" | "rejected" | "needs-newer-program" | "not-saved";

export interface Updates {
  on: boolean;
  last: { checked: number; outcome: UpdateOutcome } | null;
}

export type Subject = "program" | "model" | "dict" | "symbols" | "emoji";

export type Target =
  | { kind: "dataFolder" | "packsFolder" | "userDict" | "quickPhrases" | "glyphs" | "source" | "releases" | "issues" }
  | { kind: "pack"; id: string };

export type CaptionButton = "minimize" | "maximize" | "close";

declare global {
  interface Window {
    __TAURI__: {
      core: { invoke<T>(command: string, args?: Record<string, unknown>): Promise<T> };
    };
  }
  interface WindowEventMap {
    /** 更新下載了多少，0 到 1。 */
    updating: CustomEvent<number>;
  }
}

const invoke = <T>(command: string, args?: Record<string, unknown>) =>
  window.__TAURI__.core.invoke<T>(command, args);

export const api = {
  options: () => invoke<Options>("options"),
  setCandidateLayout: (layout: Layout) => invoke<void>("set_candidate_layout", { layout }),
  look: () => invoke<LookState>("look"),
  /** ［存進選項的名稱, 給人看的名稱］ */
  lookFonts: () => invoke<[string, string][]>("look_fonts"),
  /** 這些底色在深色模式實際用的顏色。 */
  shadeColors: (colors: string[]) => invoke<string[]>("shade_colors", { colors }),
  setLook: (look: Look, own: Look | null, picture: string | null) => invoke<void>("set_look", { look, own, picture }),
  /** 寬、高、陰影邊的寬度（各 4 位元組），接著是 RGBA 像素。 */
  renderLook: (preview: LookPreview) => invoke<ArrayBuffer>("render_look", { preview }),
  /** 只有背景；寬高是 CSS 像素，回傳格式同 `renderLook`。 */
  renderBackground: (look: Look, dark: boolean, width: number, height: number, scale: number) =>
    invoke<ArrayBuffer>("render_background", { look, dark, width, height, scale }),
  /** 取消選檔時是 `null`。 */
  choosePicture: () => invoke<string | null>("choose_picture"),
  icons: () => invoke<IconState>("icons"),
  /** 回傳工作列會不會馬上顯示新圖示。 */
  setIcons: (icons: Icons, pictures: string[]) => invoke<boolean>("set_icons", { icons, pictures }),
  /** `size` 是實際像素；回傳格式同 `renderLook`。 */
  renderIcon: (icon: string, size: number, dark: boolean) => invoke<ArrayBuffer>("render_icon", { icon, size, dark }),
  /** `pictures` 是匯入過的，選到同一張時用原本那張。取消選檔時是 `null`。 */
  chooseIcon: (pictures: string[]) => invoke<string | null>("choose_icon", { pictures }),
  setHalfwidthPunctuation: (on: boolean) => invoke<void>("set_halfwidth_punctuation", { on }),
  setCtrlPunctuation: (on: boolean) => invoke<void>("set_ctrl_punctuation", { on }),
  setToneGuessing: (on: boolean) => invoke<void>("set_tone_guessing", { on }),
  setNeighbouringKeys: (on: boolean) => invoke<void>("set_neighbouring_keys", { on }),
  setFuzzySounds: (on: boolean) => invoke<void>("set_fuzzy_sounds", { on }),
  setFuzzyPairs: (on: boolean[]) => invoke<void>("set_fuzzy_pairs", { on }),
  setMixedEnglish: (on: boolean) => invoke<void>("set_mixed_english", { on }),
  setReadingLookup: (on: boolean) => invoke<void>("set_reading_lookup", { on }),
  setNumerals: (on: boolean) => invoke<void>("set_numerals", { on }),
  setDates: (on: boolean) => invoke<void>("set_dates", { on }),
  setEmoji: (on: boolean) => invoke<void>("set_emoji", { on }),
  setQuickPhrases: (on: boolean) => invoke<void>("set_quick_phrases", { on }),
  quickPhrases: () => invoke<QuickPhrase[]>("quick_phrases"),
  /** `line` 是要放回檔案的第幾行；省略時放在最後。 */
  addQuickPhrase: (keyword: string, content: string, line?: number) =>
    invoke<QuickPhrase[]>("add_quick_phrase", { keyword, content, line }),
  removeQuickPhrase: (keyword: string, content: string) =>
    invoke<{ phrases: QuickPhrase[]; line: number | null }>("remove_quick_phrase", { keyword, content }),
  glyphPairs: () => invoke<GlyphPair[]>("glyph_pairs"),
  preferGlyph: (glyphs: [string, string], preferred: string | null) =>
    invoke<void>("prefer_glyph", { glyphs, preferred }),
  /** 不能用時失敗，錯誤是原因。 */
  setShortcut: (name: ShortcutName, key: string) => invoke<Shortcuts>("set_shortcut", { name, key }),
  open: (target: Target) => invoke<void>("open", { target }),
  /** 位置是實體像素；回傳視窗是否已放到最大。 */
  placeCaptionButtons: (area: { x: number; y: number; width: number; height: number }) =>
    invoke<boolean>("place_caption_buttons", area),
  pressCaptionButton: (button: CaptionButton) => invoke<void>("press_caption_button", { button }),
  about: () => invoke<About>("about"),
  notice: (subject: Subject) => invoke<{ file: string; text: string }>("notice", { subject }),
  model: () => invoke<Model>("model"),
  /** 請引擎再載入一次；馬上回來，結果用 `model` 看。 */
  reloadModel: () => invoke<void>("reload_model"),
  updates: () => invoke<Updates>("updates"),
  setAutoUpdate: (on: boolean) => invoke<Updates>("set_auto_update", { on }),
  /** 檢查並安裝一次更新，做完才回來；下載時有 `updating` 事件。 */
  checkUpdates: () => invoke<Updates>("check_updates"),
  packs: () => invoke<Packs>("packs"),
  setPackEnabled: (id: string, on: boolean) => invoke<Changed>("set_pack_enabled", { id, on }),
  setGroupEnabled: (group: string, on: boolean) => invoke<Changed>("set_group_enabled", { group, on }),
  enableWholeGroup: (group: string) => invoke<Changed>("enable_whole_group", { group }),
  removePack: (id: string) => invoke<Changed & { wasEnabled: boolean }>("remove_pack", { id }),
  restorePack: (id: string, enabled: boolean) => invoke<Changed>("restore_pack", { id, enabled }),
  removeGroup: (group: string) => invoke<Changed & { removed: [string, boolean][] }>("remove_group", { group }),
  restoreGroup: (removed: [string, boolean][]) => invoke<Changed>("restore_group", { removed }),
  chooseImport: () => invoke<Imported | null>("choose_import"),
  importOtherIme: (ime: string) => invoke<Imported>("import_other_ime", { ime }),
  learned: () => invoke<LearnedView>("learned"),
  forgetLearned: (reading: string, word: string) => invoke<LearnedChanged>("forget_learned", { reading, word }),
  restoreRejected: (reading: string, word: string) => invoke<LearnedChanged>("restore_rejected", { reading, word }),
  hideLearned: (reading: string, word: string) => invoke<LearnedChanged>("hide_learned", { reading, word }),
  undoLearned: () => invoke<LearnedChanged>("undo_learned"),
  forgetAllLearned: () => invoke<LearnedChanged>("forget_all_learned"),
};
