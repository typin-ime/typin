type Child = Node | string | false;
type Props = Record<string, string | number | boolean | EventListener>;

/** 建立元素。`on*` 是事件，`--*` 是 CSS 變數，布林值是有無屬性，其餘是屬性。 */
export function h<K extends keyof HTMLElementTagNameMap>(
  tag: K,
  props: Props = {},
  ...children: Child[]
): HTMLElementTagNameMap[K] {
  const el = document.createElement(tag);
  for (const [name, value] of Object.entries(props)) {
    if (typeof value === "function") el.addEventListener(name.slice(2), value);
    else if (name.startsWith("--")) el.style.setProperty(name, String(value));
    else if (typeof value === "boolean") el.toggleAttribute(name, value);
    else el.setAttribute(name, String(value));
  }
  el.append(...children.filter((c) => c !== false));
  return el;
}
