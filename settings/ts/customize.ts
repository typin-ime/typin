// 「自訂」頁：候選窗的外觀（mockup custom-1b 到 1h）。
//
// 每次改動立刻存，正在打字的程式下一次打開候選窗就會換。預覽的像素由 Rust 端畫，
// 和打字時看到的是同一份程式。

import { api, type Layout, type Look, type LookState } from "./api.js";
import { lookRows, type Row } from "./catalog.js";
import { attempt, button, h, head, icon, message, toast } from "./ui.js";

/** 換樣式時一起換的部分；字型、大小、疏密和方向留著使用者自己的。 */
type Outfit = Pick<Look, "background" | "line" | "fade" | "border" | "selection">;

interface State {
  look: Look;
  own: Look | null;
  picture: string | null;
  layout: Layout;
}

type Tab = "presets" | "background" | "border" | "text";

const plain: Look = {
  background: "system",
  line: 0,
  fade: 0,
  border: "thin",
  selection: "bar",
  font: "",
  size: 15,
  spacing: 6,
};
const outfit = ({ background, line, fade, border, selection }: Outfit): Outfit => ({ background, line, fade, border, selection });
const same = (a: Outfit, b: Outfit) => JSON.stringify(outfit(a)) === JSON.stringify(outfit(b));

const presets: { name: string; look: Outfit }[] = [
  { name: "預設", look: outfit(plain) },
  { name: "稿紙", look: { ...outfit(plain), background: "paper", selection: "fill" } },
  { name: "油桐花郵票", look: { ...outfit(plain), background: "tung", border: "stamp", selection: "fill" } },
];

const colors: [name: string, value: string][] = [
  ["米白", "#f7f2e8"],
  ["雪白", "#fcfcfa"],
  ["杏仁", "#f3dfc6"],
  ["蜜桃", "#f7d6c8"],
  ["粉櫻", "#f5d9e0"],
  ["藕紫", "#e3daeb"],
  ["霧藍", "#d5e2ee"],
  ["湖水", "#cfe6e4"],
  ["抹茶", "#dbe5c6"],
  ["檸檬", "#f6ebb3"],
  ["奶茶", "#d9bfa3"],
  ["磚紅", "#a94f3d"],
  ["芥末", "#c99a2e"],
  ["松綠", "#2f5d4c"],
  ["海軍藍", "#263f66"],
  ["茄紫", "#523a5e"],
  ["墨黑", "#26241f"],
];
const patterns = [
  ["paper", "稿紙"],
  ["tung", "油桐花"],
  ["sea", "海"],
  ["night", "月夜"],
  ["grille", "鐵窗花"],
] as const;
const borders = [
  ["thin", "細線"],
  ["thick", "粗線"],
  ["double", "雙線"],
  ["stamp", "郵票齒孔"],
] as const;
const selections = [
  ["bar", "直條"],
  ["fill", "整塊"],
  ["underline", "底線"],
  ["outline", "外框"],
] as const;
const lineNames: Record<string, string[]> = {
  paper: ["綠", "紅", "藍", "棕"],
  grille: ["薄荷綠", "磚紅", "藍", "黃銅"],
};
const tabs: [Tab, string][] = [
  ["presets", "現成樣式"],
  ["background", "背景"],
  ["border", "邊框"],
  ["text", "文字"],
];

const isColor = (background: string) => background.startsWith("#");
const isPicture = (background: string) => background.startsWith("picture:");

interface Picture {
  data: ImageData;
  margin: number;
}

/** 畫過的留著，重畫這一頁時圖不會閃一下。 */
const drawn = new Map<string, Picture>();

function unpack(bytes: ArrayBuffer): Picture {
  const [width, height, margin] = new Uint32Array(bytes, 0, 3) as unknown as [number, number, number];
  return { data: new ImageData(new Uint8ClampedArray(bytes, 12), width, height), margin };
}

function paint(canvas: HTMLCanvasElement, { data }: Picture) {
  canvas.width = data.width;
  canvas.height = data.height;
  canvas.style.width = `${data.width / devicePixelRatio}px`;
  canvas.style.height = `${data.height / devicePixelRatio}px`;
  canvas.getContext("2d")!.putImageData(data, 0, 0);
}

/** 畫不出來時留白；大的預覽會另外說明。 */
async function thumbnail(canvas: HTMLCanvasElement, key: unknown[], render: () => Promise<ArrayBuffer>) {
  const name = JSON.stringify([...key, devicePixelRatio]);
  let picture = drawn.get(name);
  if (!picture) {
    picture = await render().then(unpack, () => undefined);
    if (!picture) return;
    if (drawn.size > 150) drawn.clear();
    drawn.set(name, picture);
  }
  paint(canvas, picture);
}

const tabOf = (row?: string): Tab => {
  if (row === lookRows.background.id) return "background";
  if (row === lookRows.border.id) return "border";
  return !row || row === lookRows.presets.id ? "presets" : "text";
};

export async function customizePage(content: HTMLElement, row?: string) {
  const [state, options, shades] = await Promise.all([
    api.look(),
    api.options(),
    api.shadeColors(colors.map(([, value]) => value)),
  ]);
  draw(content, state, options.candidateLayout, shades, tabOf(row));
}

function draw(content: HTMLElement, start: LookState, layout: Layout, shades: string[], first: Tab) {
  let now: State = { look: start.look, own: start.own, picture: start.picture, layout };
  if (!now.own && !presets.some((p) => same(p.look, now.look))) now.own = now.look;
  let saved = now;
  let history: State[] = [];
  let tab = first;
  let dark = start.dark;
  let fonts: [string, string][] = [];

  // ---------- 存檔與復原 ----------
  let saving = Promise.resolve();
  const save = () => {
    const wanted = now;
    saving = saving.then(async () => {
      // 後面還有更新的就只存最後那個。
      if (wanted !== now) return;
      try {
        await api.setLook(wanted.look, wanted.own, wanted.picture);
        if (wanted.layout !== saved.layout) await api.setCandidateLayout(wanted.layout);
        saved = wanted;
      } catch (e) {
        toast(message(e));
        if (wanted !== now) return;
        now = saved;
        if (history.at(-1) === saved) history.pop();
        redraw();
      }
    });
  };
  /** `from` 是可以復原回去的樣子。 */
  const change = (next: Partial<State>, from = now) => {
    history.push(from);
    now = { ...now, ...next };
    save();
    redraw();
  };
  /** 換背景、邊框或選取：改出來的就是「自己搭的」，除非剛好等於現成的。 */
  const dress = (part: Partial<Outfit>, from = now, picture = now.picture) => {
    const look = { ...now.look, ...part };
    change({ look, picture, own: presets.some((p) => same(p.look, look)) ? now.own : look }, from);
  };
  const type = (part: Partial<Look>, from = now) => change({ look: { ...now.look, ...part } }, from);
  const isDefault = () => JSON.stringify({ ...plain, ...now.look }) === JSON.stringify(plain) && now.layout === "horizontal";

  const undo = button("復原", () => {
    const last = history.pop();
    if (!last) return;
    now = last;
    save();
    redraw();
  }, {}, 0xe7a7);
  const reset = button("恢復預設", () => change({ look: plain, layout: "horizontal" }));

  // ---------- 預覽 ----------
  const big = h("canvas", { role: "img", "aria-label": "候選窗的預覽" });
  const shade = (value: boolean, name: string) =>
    h("button", { type: "button", onclick: () => { dark = value; redraw(); } }, name);
  const light = shade(false, "淺色");
  const night = shade(true, "深色");
  const stage = h("div", { class: "stage" }, big, h("div", { class: "shade", role: "group", "aria-label": "預覽" }, light, night));

  let wanted = false;
  let busy = false;
  /** 拖曳時一次只畫一張，畫完再畫最新的。 */
  const preview = async () => {
    wanted = true;
    if (busy) return;
    busy = true;
    while (wanted) {
      wanted = false;
      await new Promise(requestAnimationFrame);
      if (!stage.isConnected) break;
      const vertical = now.layout === "vertical";
      const dpr = devicePixelRatio;
      // 四周留空，也不要壓到右下角的切換。
      const room = [stage.clientWidth - 64, stage.clientHeight - (vertical ? 96 : 48)] as const;
      try {
        paint(big, unpack(await api.renderLook({
          look: now.look,
          vertical,
          dark,
          count: 10,
          scale: (vertical ? 1.1 : 1.25) * dpr,
          max: [Math.max(room[0], 40) * dpr, Math.max(room[1], 40) * dpr],
        })));
      } catch (e) {
        toast(message(e));
      }
    }
    busy = false;
  };
  // ---------- 格子 ----------
  const tile = (key: string, on: boolean, name: string, picture: Node, onclick: () => void) =>
    h(
      "button",
      { type: "button", class: "tile", "data-key": key, "aria-pressed": String(on), onclick },
      h("span", { class: "pv", "aria-hidden": "true" }, picture),
      h("span", { class: "nm" }, name),
    );
  const grid = (name: string, kind: string, ...tiles: Node[]) =>
    h("div", { class: `tiles ${kind}`, role: "group", "aria-label": name }, ...tiles);
  /** 排好版才知道格子多大，所以等放進頁面再畫。 */
  let later: (() => void)[] = [];
  const small = (part: Outfit) => {
    const canvas = h("canvas");
    later.push(() => {
      const { clientWidth: w, clientHeight: height } = canvas.parentElement!;
      const dpr = devicePixelRatio;
      const look = { ...plain, font: now.look.font, ...outfit(part) };
      const max: [number, number] = [(w - 20) * dpr, (height - 20) * dpr];
      const showing = { look, vertical: false, dark, count: 2, scale: dpr, max };
      void thumbnail(canvas, [showing], () => api.renderLook(showing));
    });
    return canvas;
  };
  const swatch = (background: string) => {
    const canvas = h("canvas", { class: "cover" });
    const line = background === now.look.background ? now.look.line : 0;
    later.push(() => {
      const { clientWidth: w, clientHeight: height } = canvas.parentElement!;
      const look = { ...plain, background, line };
      void thumbnail(canvas, [look, dark, w, height], () => api.renderBackground(look, dark, w, height, devicePixelRatio));
    });
    return canvas;
  };
  const filled = (color: string) => {
    const span = h("span", { class: "cover" });
    span.style.background = color;
    return span;
  };
  const card = (row: Row, control: Node, id = `row-${row.id}`) =>
    h("div", { class: "card", id }, head(row.icon, row.title, row.description, control));

  const slider = (
    { name, key, unit = "", min, max }: { name: string; key: "fade" | "size" | "spacing"; unit?: string; min: number; max: number },
    commit: (value: number, from: State) => void,
  ) => {
    const output = h("output", {}, `${now.look[key]}${unit}`);
    let from: State | null = null;
    const input = h("input", { type: "range", min, max, value: now.look[key], "aria-label": name, "data-key": key });
    if (unit) input.setAttribute("aria-valuetext", output.textContent!);
    input.addEventListener("input", () => {
      from ??= now;
      now = { ...now, look: { ...now.look, [key]: input.valueAsNumber } };
      output.textContent = `${input.value}${unit}`;
      if (unit) input.setAttribute("aria-valuetext", output.textContent);
      void preview();
    });
    input.addEventListener("change", () => {
      const before = from;
      from = null;
      if (before && before.look[key] !== input.valueAsNumber) commit(input.valueAsNumber, before);
    });
    return h("span", { class: "slider" }, input, output);
  };
  const choice = (row: Row, value: string, list: readonly (readonly [string, string])[], pick: (value: string) => void) => {
    const select = h("select", { "aria-label": row.title, "data-key": row.id }, ...list.map(([id, name]) => h("option", { value: id }, name)));
    select.value = value;
    select.addEventListener("change", () => pick(select.value));
    return select;
  };

  // ---------- 四個分頁 ----------
  const choosePicture = () =>
    attempt(async () => {
      const picture = await api.choosePicture();
      if (picture && stage.isConnected) dress({ background: picture, line: 0, fade: 0 }, now, picture);
    });

  /** 用到這張圖的「自己搭的」也不能留。 */
  const removePicture = () => {
    const look = { ...now.look, background: "system", fade: 0 };
    change({ look, picture: null, own: presets.some((p) => same(p.look, look)) ? null : look });
  };

  const presetTiles = () => {
    const known = presets.find((p) => same(p.look, now.look));
    const wear = (look: Outfit) => change({ look: { ...now.look, ...outfit(look) } });
    const own = now.own;
    return [
      grid(
        "現成樣式",
        "looks",
        ...presets.map((p, i) => tile(`preset-${i}`, p === known, p.name, small(p.look), () => p !== known && wear(p.look))),
        ...(own ? [tile("preset-own", !known, "自己搭的", small(own), () => known && wear(own))] : []),
      ),
    ];
  };

  const customColor = () => {
    const { background } = now.look;
    const on = isColor(background) && !colors.some(([, value]) => value === background);
    const input = h("input", { type: "color", "aria-label": "自己調顏色", "data-key": "custom-color", value: on ? background : "#7fb7a6" });
    const sample = h("span", { class: on ? "cover" : "cover rainbow" });
    if (on) sample.style.background = background;
    let from: State | null = null;
    input.addEventListener("input", () => {
      from ??= now;
      now = { ...now, look: { ...now.look, background: input.value, line: 0, fade: 0 } };
      sample.className = "cover";
      sample.style.background = input.value;
      void preview();
    });
    input.addEventListener("change", () => {
      const before = from ?? now;
      from = null;
      dress({ background: input.value, line: 0, fade: 0 }, before);
    });
    return h("label", { class: on ? "tile on" : "tile" }, h("span", { class: "pv" }, sample), h("span", { class: "nm", "aria-hidden": "true" }, "自己調"), input);
  };

  const backgroundTiles = () => {
    const { background, line } = now.look;
    const pick = (value: string) => () => value !== background && dress({ background: value, line: 0, fade: 0 });
    const picture = now.picture;
    const lines = background === "paper" ? start.lines[0] : background === "grille" ? start.lines[1] : null;
    const dot = (color: string, i: number) => {
      const name = lineNames[background]![i]!;
      const el = h("button", {
        type: "button",
        class: "dot",
        title: name,
        "aria-label": name,
        "aria-pressed": String(line === i),
        "data-key": `line-${i}`,
        onclick: () => line !== i && dress({ line: i }),
      });
      el.style.background = color;
      return el;
    };
    const add = tile("picture", false, "匯入圖片", icon(0xe710), () => void choosePicture());
    // 這一格是動作，不是選項。
    add.removeAttribute("aria-pressed");
    add.classList.add("add");
    return [
      h("h2", {}, "顏色"),
      grid(
        "顏色",
        "colors",
        ...colors.map(([name, value], i) =>
          tile(`color-${i}`, background === value, name, filled(dark ? shades[i]! : value), pick(value)),
        ),
        customColor(),
      ),
      h("h2", {}, "圖案"),
      grid(
        "圖案",
        "patterns",
        ...patterns.map(([id, name]) => tile(id, background === id, name, swatch(id), pick(id))),
        picture
          ? tile("picture", background === picture, "我的圖", swatch(picture), pick(picture))
          : add,
      ),
      isPicture(background) &&
        h(
          "div",
          { class: "card" },
          head(
            0xe8b9,
            "我的圖",
            "圖片只留在這台電腦",
            button("換一張", () => void choosePicture(), { "data-key": "picture-change" }),
            button("移除", removePicture, { "data-key": "picture-remove" }),
          ),
        ),
      lines &&
        h("div", { class: "card" }, head(0xe790, "線條的顏色", null, h("div", { class: "dots", role: "group", "aria-label": "線條的顏色" }, ...lines.map(dot)))),
      background !== "system" &&
        !isColor(background) &&
        h(
          "div",
          { class: "card" },
          head(0xe793, "圖案淡化", null, slider({ name: "圖案淡化", key: "fade", unit: "%", min: 0, max: 90 }, (fade, from) => dress({ fade }, from))),
        ),
    ];
  };

  const borderTiles = () => [
    grid(
      "邊框",
      "looks",
      ...borders.map(([id, name]) =>
        tile(id, now.look.border === id, name, small({ ...now.look, border: id }), () => now.look.border !== id && dress({ border: id })),
      ),
    ),
  ];

  const textRows = () => {
    const { font, selection } = now.look;
    const list: [string, string][] = [["", "系統字型"], ...fonts];
    if (!list.some(([family]) => family === font)) list.push([font, font]);
    const fontSelect = choice(lookRows.font, font, list, (font) => type({ font }));
    // 每個字型用自己的樣子寫名稱。
    for (const option of fontSelect.options) if (option.value) option.style.fontFamily = JSON.stringify(option.value);
    return [
      card(
        lookRows.layout,
        choice(lookRows.layout, now.layout, [["horizontal", "橫式"], ["vertical", "直式"]], (value) => change({ layout: value as Layout })),
      ),
      card(lookRows.font, fontSelect),
      card(lookRows.size, slider({ name: "字的大小", key: "size", min: 13, max: 24 }, (size, from) => type({ size }, from))),
      card(lookRows.spacing, slider({ name: "疏密", key: "spacing", min: 3, max: 11 }, (spacing, from) => type({ spacing }, from))),
      card(lookRows.selection, choice(lookRows.selection, selection, selections, (selection) => dress({ selection }))),
    ];
  };

  // ---------- 版面 ----------
  const tabButtons = tabs.map(([id, name], i) =>
    h(
      "button",
      {
        type: "button",
        role: "tab",
        id: `tab-${id}`,
        "aria-controls": "look-panel",
        onclick: () => show(id),
        onkeydown: (e: Event) => {
          const step = { ArrowLeft: -1, ArrowRight: 1 }[(e as KeyboardEvent).key];
          if (!step) return;
          e.preventDefault();
          const next = (i + step + tabs.length) % tabs.length;
          show(tabs[next]![0]);
          tabButtons[next]!.focus();
        },
      },
      name,
    ),
  );
  const panel = h("div", { class: "options", role: "tabpanel", id: "look-panel" });
  const show = (id: Tab) => {
    tab = id;
    redraw();
    content.scrollTop = 0;
  };

  const section = h(
    "section",
    { class: "customize" },
    h("div", { class: "title" }, h("h1", {}, "自訂"), undo, reset),
    h("p", { class: "note contrast" }, "高對比模式開著，候選窗用系統的顏色，背景、邊框和選取的樣式暫時不會套用。"),
    h(
      "div",
      { class: "fitting" },
      stage,
      h("div", { class: "tabs", role: "tablist", "aria-label": "候選窗的外觀" }, ...tabButtons),
      panel,
    ),
  );

  function redraw() {
    // 動作後同一個按鈕還在，焦點就留在上面。
    const focused = panel.contains(document.activeElement) && document.activeElement?.getAttribute("data-key");
    const wasUndo = document.activeElement === undo || document.activeElement === reset;
    section.classList.toggle("upright", now.layout === "vertical");
    stage.classList.toggle("dark", dark);
    light.setAttribute("aria-pressed", String(!dark));
    night.setAttribute("aria-pressed", String(dark));
    tabs.forEach(([id], i) => {
      tabButtons[i]!.setAttribute("aria-selected", String(id === tab));
      tabButtons[i]!.tabIndex = id === tab ? 0 : -1;
    });
    later = [];
    const body = { presets: presetTiles, background: backgroundTiles, border: borderTiles, text: textRows }[tab]();
    panel.setAttribute("aria-labelledby", `tab-${tab}`);
    panel.classList.toggle("dark", dark);
    // 搜尋結果跳到這裡；文字分頁裡每一列有自己的。
    const wrapper = h("div", tab === "text" ? {} : { id: `row-${lookRows[tab].id}` }, ...body);
    panel.replaceChildren(wrapper);
    undo.disabled = history.length === 0;
    reset.disabled = isDefault();
    if (section.isConnected) for (const run of later) run();
    if (focused) panel.querySelector<HTMLElement>(`[data-key="${CSS.escape(focused)}"]`)?.focus({ preventScroll: true });
    if (wasUndo && document.activeElement !== undo && document.activeElement !== reset) {
      ([undo, reset].find((b) => !b.disabled) ?? tabButtons[tabs.findIndex(([id]) => id === tab)]!).focus();
    }
    // 還沒放進頁面時不知道多大，放進去再畫。
    if (section.isConnected) void preview();
  }

  redraw();
  content.replaceChildren(section);
  // 放進頁面時也會通知一次，第一次就在這裡畫。
  new ResizeObserver(() => {
    for (const run of later) run();
    void preview();
  }).observe(section);
  api.lookFonts().then(
    (list) => {
      fonts = list;
      if (tab === "text" && section.isConnected) redraw();
    },
    (e) => toast(message(e)),
  );
}
