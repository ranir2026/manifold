import { h } from "./dom";

/** Native browser views always draw above the page, so they step aside while an overlay is open. */
let open = 0;
let onChange = () => {};
export const overlayOpen = () => open > 0;
export const onOverlayChange = (f: () => void) => { onChange = f; };
export function hold(): () => void {
  open++;
  onChange();
  let done = false;
  return () => {
    if (done) return;
    done = true;
    open--;
    onChange();
  };
}

let closeCurrent: (() => void) | null = null;
export const closeOverlay = () => closeCurrent?.();

function layer(content: HTMLElement, dim: boolean, onClose?: () => void) {
  closeCurrent?.();
  const before = document.activeElement as HTMLElement | null;
  const release = hold();
  const root = h("div.layer" + (dim ? ".dim" : ""), {
    onpointerdown: (e: PointerEvent) => { if (e.target === root) close(); },
    onkeydown: (e: KeyboardEvent) => { if (e.key === "Escape") { e.stopPropagation(); close(); } },
    oncontextmenu: (e: Event) => e.preventDefault(),
  }, content);
  const close = () => {
    if (closeCurrent !== close) return;
    closeCurrent = null;
    root.remove();
    release();
    before?.focus?.();
    onClose?.();
  };
  closeCurrent = close;
  document.body.append(root);
  return close;
}

export interface Item { label: string; hint?: string; danger?: boolean; run: () => void }

export function menu(x: number, y: number, items: (Item | null)[]) {
  const box = h("div.menu", { role: "menu" });
  const close = layer(box, false);
  for (const i of items) {
    if (!i) { box.append(h("hr")); continue; }
    box.append(h("button" + (i.danger ? ".danger" : ""), { role: "menuitem", onclick: () => { close(); i.run(); } },
      h("span", {}, i.label), i.hint ? h("kbd", {}, i.hint) : null));
  }
  const r = box.getBoundingClientRect();
  box.style.left = `${Math.max(4, Math.min(x, innerWidth - r.width - 6))}px`;
  box.style.top = `${Math.max(4, Math.min(y, innerHeight - r.height - 6))}px`;
  const buttons = [...box.querySelectorAll("button")];
  buttons[0]?.focus();
  box.addEventListener("keydown", (e) => {
    const step = e.key === "ArrowDown" ? 1 : e.key === "ArrowUp" ? -1 : 0;
    if (!step) return;
    e.preventDefault();
    const at = buttons.indexOf(document.activeElement as HTMLButtonElement);
    buttons[(at + step + buttons.length) % buttons.length].focus();
  });
}

export function palette(items: Item[], placeholder: string) {
  const input = h("input", { placeholder, spellcheck: false, "aria-label": placeholder });
  const list = h("div.results", { role: "listbox" });
  const box = h("div.palette", {}, input, list);
  const close = layer(box, true);
  let shown: Item[] = [];
  let at = 0;
  const score = (label: string, q: string) => {
    const l = label.toLowerCase();
    const i = l.indexOf(q);
    if (i >= 0) return i === 0 ? 0 : /\W/.test(l[i - 1]) ? 1 : 2;
    let p = -1;
    for (const c of q) if ((p = l.indexOf(c, p + 1)) < 0) return -1;
    return 3;
  };
  const mark = () => {
    [...list.children].forEach((c, i) => c.classList.toggle("on", i === at));
    list.children[at]?.scrollIntoView({ block: "nearest" });
  };
  const draw = () => {
    const q = input.value.trim().toLowerCase();
    shown = q
      ? items.map((i) => [score(i.label, q), i] as const).filter(([s]) => s >= 0).sort((a, b) => a[0] - b[0]).map(([, i]) => i)
      : items;
    at = 0;
    list.replaceChildren(...shown.map((i, n) => h("div.result", {
      role: "option",
      onclick: () => { close(); i.run(); },
      onpointermove: () => { if (at !== n) { at = n; mark(); } },
    }, h("span", {}, i.label), i.hint ? h("kbd", {}, i.hint) : null)));
    if (!shown.length) list.append(h("div.none", {}, "No matches"));
    mark();
  };
  input.addEventListener("input", draw);
  input.addEventListener("keydown", (e) => {
    if (e.key === "ArrowDown" || e.key === "ArrowUp") {
      e.preventDefault();
      if (shown.length) at = (at + (e.key === "ArrowDown" ? 1 : -1) + shown.length) % shown.length;
      mark();
    } else if (e.key === "Enter") {
      const i = shown[at];
      close();
      i?.run();
    }
  });
  draw();
  input.focus();
}

export function confirmBox(title: string, detail: string, action: string, run: () => void) {
  const ok = h("button.primary", { onclick: () => { close(); run(); } }, action);
  const close = layer(h("div.dialog", { role: "alertdialog", "aria-label": title },
    h("h2", {}, title), h("p", {}, detail),
    h("div.row", {}, h("button", { onclick: () => close() }, "Cancel"), ok)), true);
  ok.focus();
}

export function panel(content: HTMLElement) {
  return layer(content, false);
}

export function message(text: string, error = false) {
  document.querySelector(".message")?.remove();
  const m = h("div.message" + (error ? ".error" : ""), { role: "status", onclick: () => m.remove() }, text);
  document.body.append(m);
  setTimeout(() => m.remove(), error ? 9000 : 3000);
}
