type Child = Node | string | null | undefined | false | "";
type Props = Record<string, unknown>;

/** h("div.class", { onclick, title }, ...children) */
type Tag<S extends string> = S extends `${infer T}.${string}` ? T : S;
type El<S extends string> = Tag<S> extends keyof HTMLElementTagNameMap ? HTMLElementTagNameMap[Tag<S>] : HTMLElement;

export function h<S extends string>(sel: S, props: Props = {}, ...kids: Child[]): El<S> {
  const [tag, ...cls] = sel.split(".");
  const el = document.createElement(tag || "div");
  if (cls.length) el.className = cls.join(" ");
  for (const [k, v] of Object.entries(props)) {
    if (v === undefined || v === null || v === false) continue;
    if (k.startsWith("on")) el.addEventListener(k.slice(2), v as EventListener);
    else if (k === "style") el.style.cssText = v as string;
    else if (k in el && k !== "role") (el as any)[k] = v;
    else el.setAttribute(k, String(v));
  }
  el.append(...kids.filter((c): c is Node | string => c !== null && c !== undefined && c !== false && c !== ""));
  return el as unknown as El<S>;
}

/** Replace what is inside, skipping the empty children `replaceChildren` would print as text. */
export const fill = (e: HTMLElement, ...kids: Child[]) => e.replaceChildren(...kids.filter((c): c is Node | string => !!c));

const P: Record<string, string> = {
  terminal: '<rect x="1.5" y="2.5" width="13" height="11" rx="2"/><path d="m4.5 6 2 2-2 2M8.5 10.5h3"/>',
  globe: '<circle cx="8" cy="8" r="6.2"/><path d="M1.8 8h12.4M8 1.8c4 4 4 8.400 0 12.4M8 1.800c-4 4-4 8.400 0 12.400"/>',
  right: '<rect x="1.500" y="2.500" width="13" height="11" rx="2"/><path d="M8 2.500v11"/>',
  down: '<rect x="1.500" y="2.500" width="13" height="11" rx="2"/><path d="M1.500 8h13"/>',
  sidebar: '<rect x="1.500" y="2.500" width="13" height="11" rx="2"/><path d="M6 2.500v11"/>',
  bell: '<path d="M4 7a4 4 0 0 1 8 0c0 3 1.200 4 1.200 4H2.800S4 10 4 7ZM6.700 13.300a1.500 1.500 0 0 0 2.600 0"/>',
  plus: '<path d="M8 3v10M3 8h10"/>',
  x: '<path d="m4 4 8 8M12 4l-8 8"/>',
  back: '<path d="M10 3 5 8l5 5"/>', fwd: '<path d="m6 3 5 5-5 5"/>',
  reload: '<path d="M13 8a5 5 0 1 1-1.500-3.500M13 2v3h-3"/>',
  min: '<path d="M3 8h10"/>', max: '<rect x="3.500" y="3.500" width="9" height="9" rx="1"/>',
  chev: '<path d="m4 6 4 4 4-4"/>', pin: '<path d="M6 2h4l-.5 4L12 9H4l2.500-3L6 2ZM8 9v5"/>',
  check: '<path d="m3.5 8.500 3 3 6-7"/>',
  external: '<path d="M9 2.500h4.500V7M13 3 7.500 8.500M11.500 9.500v3a1 1 0 0 1-1 1h-7a1 1 0 0 1-1-1v-7a1 1 0 0 1 1-1h3"/>',
};
export function icon(name: string, size = 14): SVGSVGElement {
  const s = document.createElementNS("http://www.w3.org/2000/svg", "svg");
  s.setAttribute("viewBox", "0 0 16 16");
  s.setAttribute("width", String(size));
  s.setAttribute("height", String(size));
  s.setAttribute("aria-hidden", "true");
  s.innerHTML = P[name] ?? "";
  return s;
}
