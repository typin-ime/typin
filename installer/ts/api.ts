// Rust 端指令的型別（installer/src）。畫面只透過這裡和系統打交道。

export type FeatureId =
  | "mixedEnglish"
  | "fuzzySounds"
  | "toneGuessing"
  | "neighbouringKeys"
  | "emoji"
  | "quickPhrases"
  | "readingLookup";

export interface Feature {
  id: FeatureId;
  on: boolean;
}

export interface Pack {
  name: string;
  samples: string[];
  on: boolean;
}

export interface Start {
  /** 已經裝過，這次是更新。 */
  update: boolean;
  features: Feature[];
  packs: Pack[];
}

export type Outcome =
  | { kind: "done" }
  /** 程式的部分成功了，但使用者的檔案沒有全部處理好。 */
  | { kind: "doneExcept"; message: string }
  | { kind: "cancelled" }
  | { kind: "failed"; message: string };

export interface Progress {
  value: number;
  /** 正在裝或移除什麼；沒變時是 `null`。 */
  item: string | null;
}

declare global {
  interface Window {
    __TAURI__: {
      core: { invoke<T>(command: string, args?: Record<string, unknown>): Promise<T> };
    };
  }
  interface WindowEventMap {
    installing: CustomEvent<Progress>;
    /** 安裝中有人要關視窗。 */
    closing: CustomEvent<null>;
    removing: CustomEvent<Progress>;
  }
}

const invoke = <T>(command: string, args?: Record<string, unknown>) =>
  window.__TAURI__.core.invoke<T>(command, args);

export const api = {
  start: () => invoke<Start>("start"),
  /** `packs` 是要開啟的名稱。安裝完、取消或失敗才回來。 */
  install: (features: Feature[], packs: string[]) => invoke<Outcome>("install", { features, packs }),
  /** 重新啟動電腦。有程式還沒存檔時，Windows 會先問。 */
  restart: () => invoke<void>("restart"),
  startRemoving: () => invoke<{ words: number }>("start"),
  /** `erase` 是連使用者的詞和設定一起刪掉。 */
  remove: (erase: boolean) => invoke<Outcome>("remove", { erase }),
  stop: () => invoke<void>("stop"),
  minimize: () => invoke<void>("minimize"),
  close: () => invoke<void>("close"),
  /** 視窗跟著文字放大幾倍。 */
  fit: (scale: number) => invoke<void>("fit", { scale }),
};
