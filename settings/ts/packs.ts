// 詞庫頁：自訂詞與主題詞庫（mockup `set-3d`、`set-3f`、`set-3o`）。

import { api, type Changed, type Group, type Imported, type Pack, type Packs } from "./api.js";
import { importRow, userDictRow, type Row } from "./catalog.js";
import { attempt, button, count, expander, h, head, icon, toast, toggle, toggleWith } from "./ui.js";

/** 群組的圖示；沒列在這裡的用一般詞庫的。 */
const groupIcons: Record<string, number> = { 動漫與遊戲: 0xe7fc, 台灣地名與路名: 0xe707 };
const packIcon = 0xe8a5;
const groupIcon = (group: Group) => (group.imported ? undefined : groupIcons[group.name]) ?? packIcon;

const imeIcon = 0xe765;

const packRowId = (pack: Pack) => `pack-${pack.id}`;
const groupRowId = (group: Group) => `group-${group.id}`;
const imeRow = (ime: string): Row => ({ id: `ime-${ime}`, icon: imeIcon, title: ime, description: "在這台電腦上找到" });

/** 現在有的群組與主題詞庫，給搜尋用。 */
export async function packRows(): Promise<Row[]> {
  const { groups, packs, otherImes } = await api.packs();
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
    ...otherImes.map((ime) => ({ ...imeRow(ime), description: "從其他輸入法匯入" })),
  ];
}

const expanded = new Set<string>();
/** 最近畫的清單；重畫後舊清單上的動作（復原、還沒回來的開關）也要更新到它。 */
let shown: HTMLElement | null = null;

/** `row` 是搜尋選到的項目；在群組裡的話，先把群組展開。 */
export async function packsPage(content: HTMLElement, row?: string) {
  const packs = await api.packs();
  const holder = packs.groups.find((group) => group.packs.some((pack) => packRowId(pack) === row));
  if (holder) expanded.add(groupRowId(holder));
  draw(content, packs);
}

/** 原本的按鈕跟著那一列不見了，焦點改放到「選擇檔案」。 */
const focusImport = () => document.getElementById(`row-${importRow.id}`)?.querySelector("button")?.focus();

function draw(content: HTMLElement, { groups, packs, otherImes }: Packs) {
  const apply = (changed: Changed) => {
    if (changed.warning) toast(changed.warning);
    // 使用者可能已經切到別頁。
    if (!shown?.isConnected) return;
    const key = document.activeElement?.getAttribute("data-key");
    draw(content, changed);
    if (key) content.querySelector<HTMLElement>(`[data-key="${CSS.escape(key)}"]`)?.focus();
  };
  const importer = (label: string, send: () => Promise<Imported | null>, attributes: Record<string, string> = {}) => {
    const start = button(label, () => {
      start.disabled = true;
      void attempt(async () => {
        const done = await send();
        if (!done) return;
        apply(done);
        focusImport();
        if (done.warning) return;
        const split = done.parts > 1 ? `，分成 ${done.parts} 個小詞庫` : "";
        const left = done.leftOut > 0 ? `，另外 ${count(done.leftOut)} 個沒辦法匯入` : "";
        toast(`已匯入 ${count(done.words)} 個詞${split}${left}`, {
          label: "復原",
          run: () =>
            void attempt(async () => apply(await (done.parts > 1 ? api.removeGroup : api.removePack)(done.id))),
        });
      }).finally(() => {
        start.disabled = false;
      });
    }, attributes);
    return start;
  };
  const imeCard = (ime: string) => {
    const { id, icon, title, description } = imeRow(ime);
    const start = importer("匯入", () => api.importOtherIme(ime), { "aria-label": `匯入${ime}的詞庫` });
    return h("div", { class: "card", id: `row-${id}` }, head(icon, title, description, start));
  };

  const official = groups.filter((group) => !group.imported);
  const imported = groups.filter((group) => group.imported);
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
    official.length > 0 && h("h3", {}, "官方提供"),
    ...official.map((group) => groupCard(group, apply)),
    imported.length + packs.length > 0 && h("h3", {}, "已匯入"),
    ...imported.map((group) => groupCard(group, apply)),
    ...packs.map((pack) => packCard(pack, apply)),
    h(
      "div",
      { class: "card", id: `row-${importRow.id}` },
      head(importRow.icon, importRow.title, importRow.description, importer("選擇檔案", api.chooseImport, { class: "btn primary" })),
    ),
    otherImes.length > 0 && h("h3", {}, "從其他輸入法匯入"),
    ...otherImes.map(imeCard),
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
      const now = packs.groups.find(({ id }) => id === group.id);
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
    (wanted) => change(() => api.setGroupEnabled(group.id, wanted)),
    state,
    `on-${groupRowId(group)}`,
  );
  const all = button(
    "全部開啟",
    () => {
      void attempt(async () => {
        await change(() => api.enableWholeGroup(group.id));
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
  const remove = async () => {
    const { removed, ...changed } = await api.removeGroup(group.id);
    apply(changed);
    focusImport();
    toast(`已移除「${group.name}」`, {
      label: "復原",
      run: () => void attempt(async () => apply(await api.restoreGroup(removed))),
    });
  };
  const categories = [...new Set(group.packs.map((pack) => pack.category))];
  const overlapping = group.packs.reduce((sum, pack) => sum + pack.words, 0) > group.words;
  const panel = h(
    "div",
    { class: "panel" },
    ...(single ? [] : categories).flatMap((category, i) => [
      h("div", { class: "top" }, h("h4", {}, category || "小詞庫"), i === 0 && all),
      h("ul", { class: "kids", "aria-label": category || "小詞庫" }, ...group.packs.filter((pack) => pack.category === category).map(item)),
    ]),
    overlapping && h("p", { class: "t2 overlap" }, "同一個詞可能在好幾個小詞庫裡，關掉其中一個，詞不一定會消失。"),
    fieldList([
      ["詞數", count(group.words)],
      ["版本", group.version],
      ["來源", group.source],
      ["授權", group.license],
    ]),
    group.imported &&
      h(
        "div",
        { class: "actions" },
        button("開啟資料夾", () => attempt(() => api.open({ kind: "packsFolder" }))),
        button("移除", () => attempt(remove), { class: "btn danger" }),
      ),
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

function packCard(pack: Pack, apply: (c: Changed) => void): HTMLElement {
  const remove = async () => {
    const { wasEnabled, ...changed } = await api.removePack(pack.id);
    apply(changed);
    focusImport();
    toast(`已移除「${pack.name}」`, {
      label: "復原",
      run: () => void attempt(async () => apply(await api.restorePack(pack.id, wasEnabled))),
    });
  };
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
