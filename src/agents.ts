import { fill, h, icon } from "./dom";
import type { Subagent } from "./types";

const ROW = 22;
const MOST = 5;

export const clock = (ms: number) => {
  const s = Math.max(0, Math.round(ms / 1000));
  const two = (n: number) => String(n).padStart(2, "0");
  return s < 3600 ? `${Math.floor(s / 60)}:${two(s % 60)}` : `${Math.floor(s / 3600)}:${two(Math.floor(s / 60) % 60)}:${two(s % 60)}`;
};

/** What the strip shows: a line each while they work, one line for all once they are done. */
export function lines(list: Subagent[], open: boolean) {
  const over = list.length > 0 && list.every((a) => a.state !== "running");
  // Past the visible rows, the ones still working come first.
  const rows = list.length > MOST ? [...list].sort((a, b) => Number(a.state !== "running") - Number(b.state !== "running")) : list;
  const shown = over && !open ? [] : rows;
  const bad = list.filter((a) => a.state === "stopped").length;
  const summary = over ? `${list.length} ${list.length === 1 ? "subagent" : "subagents"} finished${bad ? `, ${bad} stopped early` : ""}` : null;
  return { shown, summary, height: list.length ? (Math.min(shown.length, MOST) + (over ? 1 : 0)) * ROW + 9 : 0 };
}

interface Strip { box: HTMLElement; list: Subagent[]; open: boolean; peek: string | null; card: HTMLElement; sig: string; refit: () => void }
const strips = new Map<HTMLElement, Strip>();

export function drawAgents(view: HTMLElement, list: Subagent[], refit: () => void) {
  let s = strips.get(view);
  if (!list.length) {
    if (!s) return;
    s.box.remove();
    s.card.remove();
    strips.delete(view);
    view.style.removeProperty("--agents");
    return;
  }
  if (!s) {
    // Clicking here must not take the keyboard away from the chat.
    const keep = (e: Event) => e.preventDefault();
    s = { box: h("div.agents", { role: "group", "aria-label": "Subagents", onmousedown: keep }), list, open: false, peek: null, card: h("div.peek"), sig: "", refit };
    strips.set(view, s);
    view.append(s.box);
  }
  // A new round starts unfolded again.
  if (list.some((a) => a.state === "running")) s.open = false;
  s.list = list;
  s.refit = refit;
  render(view, s);
}

function render(view: HTMLElement, s: Strip) {
  const { shown, summary, height } = lines(s.list, s.open);
  // The caller resets the view's style on every draw.
  view.style.setProperty("--agents", `${height}px`);
  const again = () => { render(view, s); s.refit(); };
  const sig = JSON.stringify([s.list, s.open, s.peek]);
  if (sig === s.sig) return;
  s.sig = sig;
  const from = Math.min(...s.list.map((a) => a.started));
  const to = Math.max(...s.list.map((a) => a.ended ?? 0));
  const make = () => {
    const sum = summary ? h("button.sum.done", { "aria-expanded": String(s.open), onclick: () => { s.open = !s.open; s.peek = null; again(); } },
      icon("check"), h("span.now", {}, summary), h("time", {}, clock(to - from)), icon("chev", 12)) : null;
    return [sum, ...shown.map((a) => h(`button.agent.${a.state}`, {
      title: "Show details", "data-id": a.id, "aria-expanded": String(s.peek === a.id),
      onclick: () => { s.peek = s.peek === a.id ? null : a.id; again(); },
    }, a.state === "running" ? h("span.spin") : icon(a.state === "done" ? "check" : "x"),
      h("b", {}, a.name), h("span.now", {}, a.state === "running" ? a.now : a.state === "stopped" ? "Stopped early" : a.result || "Finished"),
      h("time", {}, clock((a.ended ?? Date.now()) - a.started))))];
  };
  const top = s.box.scrollTop;
  // Keep the element under the pointer while its text changes, or a click could be lost.
  const next = make().filter((e) => e !== null);
  const old = [...s.box.children] as HTMLElement[];
  if (old.length === next.length && old.every((e, i) => e.dataset.id === next[i].dataset.id && e.className === next[i].className)) {
    old.forEach((e, i) => {
      e.setAttribute("aria-expanded", next[i].getAttribute("aria-expanded")!);
      [...e.children].forEach((c, j) => { const n = next[i].children[j]; if (c.textContent !== n.textContent) c.textContent = n.textContent; });
    });
  } else fill(s.box, ...next);
  s.box.scrollTop = top;

  const a = shown.find((x) => x.id === s.peek);
  if (!a) { s.peek = null; s.card.remove(); return; }
  fill(s.card,
    h("h3", {}, a.kind && a.kind !== a.name ? `Task (${a.kind})` : "Task"), h("p", {}, a.task || a.name),
    ...(a.steps.length ? [h("h3", {}, "Latest steps"), h("ol", {}, ...a.steps.map((x) => h("li", {}, x)))] : []),
    ...(a.state !== "running" && a.result ? [h("h3", {}, "Result"), h("p", {}, a.result)] : []));
  if (!s.card.isConnected) view.append(s.card);
}

if (typeof document !== "undefined") {
  setInterval(() => {
    for (const [view, s] of strips) {
      if (!view.isConnected) { strips.delete(view); continue; }
      for (const a of s.list) {
        if (a.state !== "running") continue;
        const t = s.box.querySelector(`[data-id="${CSS.escape(a.id)}"] time`);
        if (t) t.textContent = clock(Date.now() - a.started);
      }
    }
  }, 1000);
  // A click anywhere else puts the details away.
  addEventListener("pointerdown", (e) => {
    for (const [view, s] of strips) if (s.peek && !s.card.contains(e.target as Node) && !s.box.contains(e.target as Node)) { s.peek = null; render(view, s); }
  }, true);
}
