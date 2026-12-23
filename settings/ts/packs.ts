// 主題詞庫頁（mockup 3d）。

import { api, type Changed, type Pack, type Preview } from "./api.js";
import { confirmView } from "./confirm.js";
import { attempt, button, count, expander, h, head, icon, toast, toggle } from "./ui.js";

const expanded = new Set<string>();
/** 還沒按「匯入」的確認頁；切到別頁再回來時，選好的讀音都還在。 */
let draft: HTMLElement | null = null;
/** 最近畫的清單；重畫後舊清單上的動作（復原、還沒回來的開關）也要更新到它。 */
let shown: HTMLElement | null = null;

export async function packsPage(content: HTMLElement) {
  if (draft) {
    content.replaceChildren(draft);
    return;
  }
  const packs = await api.packs();
  draw(content, packs);
}

function draw(content: HTMLElement, packs: Pack[]) {
  const apply = (changed: Changed) => {
    if (changed.warning) toast(changed.warning);
    // 使用者可能已經切到別頁。
    if (!shown?.isConnected) return;
    const key = document.activeElement?.getAttribute("data-key");
    draw(content, changed.packs);
    if (key) content.querySelector<HTMLElement>(`[data-key="${CSS.escape(key)}"]`)?.focus();
  };
  const confirm = (preview: Preview, reviewing: boolean) => {
    const finish = () => {
      const shown = draft?.isConnected;
      draft = null;
      return shown;
    };
    draft = confirmView(preview, {
      reviewing,
      done: (changed) => {
        toast(changed.warning ?? (reviewing ? `已更新「${preview.title}」的注音` : `已匯入 ${count(preview.words)} 個詞，現在就能打`));
        if (finish()) draw(content, changed.packs);
      },
      cancelled: () => {
        if (finish()) void attempt(() => packsPage(content));
      },
      replaced: (next) => confirm(next, reviewing),
    });
    if (location.hash === "#packs") {
      content.replaceChildren(draft);
      content.scrollTop = 0;
      draft.querySelector("h1")?.focus();
    }
  };

  const choose = button("選擇檔案", () => {
    choose.disabled = true;
    void attempt(async () => {
      const preview = await api.chooseImport();
      if (preview) confirm(preview, false);
    }).finally(() => {
      choose.disabled = false;
    });
  }, { class: "btn primary" });

  const section = h(
    "section",
    {},
    h("h1", {}, "主題詞庫"),
    h("h2", {}, "你匯入的"),
    ...packs.map((pack) => packCard(pack, apply, (preview) => confirm(preview, true))),
    h(
      "div",
      { class: "card", id: "row-import" },
      head(0xe8b5, "匯入主題詞庫", "任何文字檔或 CSV，一行一個詞；注音會自動標好，只請你確認破音字與罕用字", choose),
    ),
    h("p", { class: "note" }, "匯入的主題詞庫只存在這台電腦。開著的時候，裡面的詞不會搶走更常用的同音詞。"),
  );
  shown = section;
  content.replaceChildren(section);
}

function packCard(pack: Pack, apply: (c: Changed) => void, confirm: (p: Preview) => void): HTMLElement {
  const remove = async () => {
    const { wasEnabled, ...changed } = await api.removePack(pack.id);
    apply(changed);
    document.getElementById("row-import")?.querySelector("button")?.focus();
    toast(`已移除「${pack.name}」`, {
      label: "復原",
      run: () => void attempt(async () => apply(await api.restorePack(pack.id, wasEnabled))),
    });
  };
  const review = button("重新確認注音", () => {
    review.disabled = true;
    void attempt(async () => {
      const preview = await api.reviewPack(pack.id);
      if (preview) confirm(preview);
      else toast(`「${pack.name}」裡沒有需要確認的注音`);
    }).finally(() => {
      review.disabled = false;
    });
  });
  const fields: [string, string][] = pack.error
    ? [["讀不進來", pack.error]]
    : [
        ["詞數", count(pack.words)],
        ["版本", pack.version || "沒有寫"],
        ["來源", pack.source || "沒有寫"],
        ["授權", pack.license || "沒有寫"],
      ];
  const panel = h(
    "div",
    { class: "panel" },
    h("dl", {}, ...fields.flatMap(([k, v]) => [h("dt", {}, k), h("dd", {}, v)])),
    h(
      "div",
      { class: "actions" },
      button("開啟檔案", () => attempt(() => api.open({ kind: "pack", id: pack.id }))),
      !pack.error && review,
      button("移除", () => attempt(remove), { class: "btn danger" }),
    ),
  );
  const samples = pack.error
    ? h("span", { class: "error" }, icon(0xe7ba), " 檔案有錯，暫時沒有作用")
    : h("span", { class: "samples" }, ...pack.samples.map((s) => h("span", {}, s)));
  return h(
    "div",
    { class: "card" },
    head(
      0xe8a5,
      pack.name,
      samples,
      toggle(pack.name, pack.enabled, async (on) => apply(await api.setPackEnabled(pack.id, on)), `on-${pack.id}`),
      expander(
        pack.name,
        panel,
        expanded.has(pack.id),
        (open) => (open ? expanded.add(pack.id) : expanded.delete(pack.id)),
        `open-${pack.id}`,
      ),
    ),
    panel,
  );
}
