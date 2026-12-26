// 詞庫頁：自訂詞與主題詞庫（mockup `set-3d`、`set-3o`）。

import { api, type Changed, type Group, type Pack, type Packs, type Preview } from "./api.js";
import { importRow, userDictRow, type Row } from "./catalog.js";
import { confirmView } from "./confirm.js";
import { attempt, button, count, expander, h, head, icon, toast, toggle, toggleWith } from "./ui.js";

/** 群組的圖示；沒列在這裡的用一般詞庫的。 */
const groupIcons: Record<string, number> = { 動漫與遊戲: 0xe7fc, 台灣地名與路名: 0xe707 };
const packIcon = 0xe8a5;
const groupIcon = (group: Group) => groupIcons[group.name] ?? packIcon;

const packRowId = (pack: Pack) => `pack-${pack.id}`;
const groupRowId = (group: Group) => `group-${group.name}`;

/** 現在有的群組與主題詞庫，給搜尋用。 */
export async function packRows(): Promise<Row[]> {
  const { groups, packs } = await api.packs();
  const row = (pack: Pack, icon: number): Row => ({
    id: packRowId(pack),
    icon,
    title: pack.name,
    description: pack.samples.join("、"),
  });
  return [
    ...groups.flatMap((group) => [
      { id: groupRowId(group), icon: groupIcon(group), title: group.name, description: group.samples.join("、") },
      // 只有一包時，卡片上沒有小詞庫可以跳過去。
      ...(group.packs.length > 1 ? group.packs.map((pack) => row(pack, groupIcon(group))) : []),
    ]),
    ...packs.map((pack) => row(pack, packIcon)),
  ];
}

const expanded = new Set<string>();
/** 還沒按「匯入」的確認頁；切到別頁再回來時，選好的讀音都還在。 */
let draft: HTMLElement | null = null;
/** 最近畫的清單；重畫後舊清單上的動作（復原、還沒回來的開關）也要更新到它。 */
let shown: HTMLElement | null = null;

/** `row` 是搜尋選到的項目；在群組裡的話，先把群組展開。 */
export async function packsPage(content: HTMLElement, row?: string) {
  if (draft) {
    content.replaceChildren(draft);
    return;
  }
  const packs = await api.packs();
  const holder = packs.groups.find((group) => group.packs.some((pack) => packRowId(pack) === row));
  if (holder) expanded.add(groupRowId(holder));
  draw(content, packs);
}

function draw(content: HTMLElement, { groups, packs }: Packs) {
  const apply = (changed: Changed) => {
    if (changed.warning) toast(changed.warning);
    // 使用者可能已經切到別頁。
    if (!shown?.isConnected) return;
    const key = document.activeElement?.getAttribute("data-key");
    draw(content, changed);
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
        if (finish()) draw(content, changed);
      },
      cancelled: () => {
        if (finish()) void attempt(() => packsPage(content));
      },
      replaced: (next) => confirm(next, reviewing),
    });
    if (location.hash === "#lexicon") {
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
    h("h1", {}, "詞庫"),
    h(
      "div",
      { class: "card", id: `row-${userDictRow.id}` },
      head(
        userDictRow.icon,
        userDictRow.title,
        userDictRow.description,
        button("開啟檔案", () => attempt(() => api.open({ kind: "userDict" })), { "aria-label": "開啟自訂詞的檔案" }),
      ),
    ),
    h("h2", {}, "主題詞庫"),
    groups.length > 0 && h("h3", {}, "官方提供"),
    ...groups.map((group) => groupCard(group, apply)),
    packs.length > 0 && h("h3", {}, "已匯入"),
    ...packs.map((pack) => packCard(pack, apply, (preview) => confirm(preview, true))),
    h(
      "div",
      { class: "card", id: `row-${importRow.id}` },
      head(importRow.icon, importRow.title, importRow.description, choose),
    ),
    h("p", { class: "note" }, "匯入的主題詞庫只存在這台電腦。開著的時候，裡面的詞不會搶走更常用的同音詞。"),
  );
  shown = section;
  content.replaceChildren(section);
}

const sampleList = (words: string[]) => h("span", { class: "samples" }, ...words.map((word) => h("span", {}, word)));

const fieldList = (fields: [string, string][]) =>
  h("dl", {}, ...fields.filter(([, v]) => v).flatMap(([k, v]) => [h("dt", {}, k), h("dd", {}, v)]));

/** 群組的卡片。只有一包的群組沒有東西可以選，看起來就是一般的一包。 */
function groupCard(group: Group, apply: (c: Changed) => void): HTMLElement {
  const total = group.packs.length;
  const single = total === 1;
  let on = new Set(group.packs.filter((pack) => pack.enabled).map((pack) => pack.id));
  const state = () => {
    if (on.size === 0) return "關";
    if (single) return "開";
    return on.size === total ? "全部開啟" : `已開 ${on.size} 個，共 ${total} 個`;
  };

  // 就地更新，不重畫：開關的過渡、焦點與捲動位置才不會跳掉。
  let latest = 0;
  const change = async (send: () => Promise<Changed>) => {
    const request = ++latest;
    const update = (packs: Packs) => {
      // 後面還有改動沒回來時，這份清單已經是舊的。
      if (request !== latest) return;
      const now = packs.groups.find(({ name }) => name === group.name);
      on = new Set(now?.packs.filter((pack) => pack.enabled).map((pack) => pack.id));
      for (const [id, { show }] of switches) show(on.has(id));
      whole.show(on.size > 0);
      all.hidden = on.size === total;
    };
    try {
      const changed = await send();
      if (!card.isConnected) return apply(changed);
      if (changed.warning) toast(changed.warning);
      update(changed);
    } catch (e) {
      update(await api.packs());
      throw e;
    }
  };

  const whole = toggleWith(
    group.name,
    on.size > 0,
    (wanted) => change(() => api.setGroupEnabled(group.name, wanted)),
    state,
    `on-${groupRowId(group)}`,
  );
  const all = button(
    "全部開啟",
    () => {
      void attempt(async () => {
        await change(() => api.enableWholeGroup(group.name));
        // 按鈕全開之後就收起來，焦點要有地方去。
        if (all.hidden) whole.input.focus();
      });
    },
    { "aria-label": `全部開啟「${group.name}」的小詞庫`, hidden: on.size === total },
  );
  const switches = new Map(
    group.packs.map((pack) => [
      pack.id,
      toggleWith(pack.name, pack.enabled, (wanted) => change(() => api.setPackEnabled(pack.id, wanted)), null, `on-${pack.id}`),
    ]),
  );
  const item = (pack: Pack) =>
    h(
      "li",
      { id: `row-${packRowId(pack)}` },
      h("div", { class: "tx" }, h("div", { class: "t1" }, pack.name), h("div", { class: "t2" }, sampleList(pack.samples))),
      switches.get(pack.id)!.element,
    );
  const categories = [...new Set(group.packs.map((pack) => pack.category))];
  const panel = h(
    "div",
    { class: "panel" },
    ...(single ? [] : categories).flatMap((category, i) => [
      h("div", { class: "top" }, h("h4", {}, category), i === 0 && all),
      h("ul", { class: "kids", "aria-label": category }, ...group.packs.filter((pack) => pack.category === category).map(item)),
    ]),
    !single && h("p", { class: "t2 overlap" }, "同一個詞可能在好幾個小詞庫裡，關掉其中一個，詞不一定會消失。"),
    fieldList([
      ["詞數", count(group.words)],
      ["版本", group.version],
      ["來源", group.source],
      ["授權", group.license],
    ]),
  );
  const key = groupRowId(group);
  const card = h(
    "div",
    { class: "card" },
    h(
      "div",
      { id: `row-${key}` },
      head(
        groupIcon(group),
        group.name,
        sampleList(group.samples),
        whole.element,
        expander(group.name, panel, expanded.has(key), (open) => (open ? expanded.add(key) : expanded.delete(key)), `open-${key}`),
      ),
    ),
    panel,
  );
  return card;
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
        ["版本", pack.version],
        ["來源", pack.source],
        ["授權", pack.license],
      ];
  const panel = h(
    "div",
    { class: "panel" },
    fieldList(fields),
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
    : sampleList(pack.samples);
  const enabled = toggle(
    pack.name,
    pack.enabled,
    async (on) => {
      const changed = await api.setPackEnabled(pack.id, on);
      // 清單沒有重畫過就不用重畫，開關的過渡才不會被打斷。
      if (!enabled.isConnected) return apply(changed);
      if (changed.warning) toast(changed.warning);
    },
    `on-${pack.id}`,
  );
  return h(
    "div",
    { class: "card", id: `row-${packRowId(pack)}` },
    head(
      packIcon,
      pack.name,
      samples,
      enabled,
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
