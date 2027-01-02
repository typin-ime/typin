// 「自訂」頁的候選窗與工作列圖示共用的：Rust 端畫的預覽、選項的格子、淺色與深色的切換。

import { h } from "./ui.js";

/** 還在存的選擇。離開那一頁再讀設定之前要等它。 */
export const saving = { done: Promise.resolve() };

export interface Picture {
  data: ImageData;
  margin: number;
}

/** 畫過的留著，重畫這一頁時圖不會閃一下。 */
const drawn = new Map<string, Picture>();

export function unpack(bytes: ArrayBuffer): Picture {
  const [width, height, margin] = new Uint32Array(bytes, 0, 3) as unknown as [number, number, number];
  return { data: new ImageData(new Uint8ClampedArray(bytes, 12), width, height), margin };
}

export function paint(canvas: HTMLCanvasElement, { data }: Picture) {
  canvas.width = data.width;
  canvas.height = data.height;
  canvas.style.width = `${data.width / devicePixelRatio}px`;
  canvas.style.height = `${data.height / devicePixelRatio}px`;
  canvas.getContext("2d")!.putImageData(data, 0, 0);
}

/** 畫不出來時留白；大的預覽會另外說明。 */
export async function thumbnail(canvas: HTMLCanvasElement, key: unknown[], render: () => Promise<ArrayBuffer>) {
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

export const tile = (key: string, on: boolean, name: string, picture: Node, onclick: () => void) =>
  h(
    "button",
    { type: "button", class: "tile", "data-key": key, "aria-pressed": String(on), onclick },
    h("span", { class: "pv", "aria-hidden": "true" }, picture),
    h("span", { class: "nm" }, name),
  );
export const grid = (name: string, kind: string, ...tiles: Node[]) =>
  h("div", { class: `tiles ${kind}`, role: "group", "aria-label": name }, ...tiles);

/** 預覽淺色或深色的切換。 */
export function shadeSwitch(choose: (dark: boolean) => void) {
  const option = (value: boolean, name: string) => h("button", { type: "button", onclick: () => choose(value) }, name);
  const light = option(false, "淺色");
  const night = option(true, "深色");
  const show = (dark: boolean) => {
    light.setAttribute("aria-pressed", String(!dark));
    night.setAttribute("aria-pressed", String(dark));
  };
  return { element: h("div", { class: "shade", role: "group", "aria-label": "預覽" }, light, night), show };
}
