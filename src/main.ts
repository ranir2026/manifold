import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { api, quiet } from "./api";
import { fill, h, icon } from "./dom";
import { place, zone, type Rect, type Zone } from "./layout";
import { drawAgents } from "./agents";
import { closeOverlay, confirmBox, hold, menu, message, onOverlayChange, overlayOpen, palette, panel, type Item } from "./overlay";
import { bindings, comboOf, DEFAULTS, pretty, type Action } from "./shortcuts";
import "./styles.css";
import { Term } from "./term";
import type { ConfigReply, Pane, Session, Snapshot, Surface, Workspace } from "./types";

const win = getCurrentWindow();
let state: Snapshot = { sessions: [], selected: "", workspaces: [], notifications: [] };
let cfg!: ConfigReply;
let keys = new Map<string, Action>();
let fontDelta = Number(localStorage.fontDelta ?? 0);
let sidebarOn = localStorage.sidebar !== "off";
let sidebarW = Number(localStorage.sidebarW) || 240;

const terms = new Map<string, Term>();
const current = (): Workspace | undefined => state.workspaces.find((w) => w.id === state.selected);
const focusedPane = (): Pane | undefined => { const w = current(); return w?.panes.find((p) => p.id === w.focused_pane); };
const focused = (): Surface | undefined => { const p = focusedPane(); return p?.surfaces.find((s) => s.id === p.selected); };
const hint = (a: Action) => { for (const [k, v] of keys) if (v === a) return pretty(k); return undefined; };
const tip = (text: string, a: Action) => (hint(a) ? `${text} (${hint(a)})` : text);

// ---------- frame ----------

const list = h("div.workspaces", { role: "listbox", "aria-label": "Workspaces" });
const bell = h("button.icon", { onclick: () => toggleNotes() }, icon("bell", 15));
const newBtn = h("button.icon", {
  onclick: () => run("newWorkspace"),
  oncontextmenu: (e: MouseEvent) => { e.preventDefault(); shellMenu(e.clientX, e.clientY); },
}, icon("plus", 15));
const sessions = h("div.sessions", { role: "listbox", "aria-label": "Claude sessions" });
const past = h("section.past", {}, h("button.fold", { onclick: () => { localStorage.sessions = localStorage.sessions === "off" ? "on" : "off"; drawSessions(); } }, icon("chev", 12), h("span", {}, "Claude sessions")), sessions);
const toggleBtn = h("button.icon", { onclick: () => run("toggleSidebar") }, icon("sidebar", 15));
const side = h("aside.side", {}, h("div.tools", { "data-tauri-drag-region": "" }, toggleBtn, bell, newBtn), list, past, h("div.grip", { onpointerdown: dragSidebar }));
const title = h("div.title", { "data-tauri-drag-region": "" });
const showBtn = h("button.icon.show", { onclick: () => run("toggleSidebar") }, icon("sidebar", 15));
const dock = h("div.dock", { role: "group", "aria-label": "Minimized panes" });
const top = h("header.top", { "data-tauri-drag-region": "" }, showBtn, title, dock,
  h("div.caption", {},
    h("button", { "aria-label": "Minimize", onclick: () => win.minimize() }, icon("min")),
    h("button", { "aria-label": "Maximize", onclick: () => win.toggleMaximize() }, icon("max")),
    h("button.close", { "aria-label": "Close", onclick: () => win.close() }, icon("x"))));
const stage = h("main.stage");
document.getElementById("app")!.append(side, h("div.right", {}, top, stage));

/** Update children in place, so an element under the pointer survives a redraw. */
function keyed<T, E extends HTMLElement>(box: HTMLElement, map: Map<string, E>, items: T[], id: (t: T) => string, make: (t: T) => E, update: (e: E, t: T) => void) {
  const live = new Set(items.map(id));
  for (const [k, e] of map) if (!live.has(k)) { e.remove(); map.delete(k); }
  let prev: Element | null = null;
  for (const t of items) {
    let e = map.get(id(t));
    if (!e) map.set(id(t), (e = make(t)));
    const at: Element | null = prev ? prev.nextElementSibling : box.firstElementChild;
    if (e !== at) box.insertBefore(e, at);
    update(e, t);
    prev = e;
  }
}
const sigs = new WeakMap<HTMLElement, string>();
/** Skip a rebuild when nothing it shows has changed. */
function changed(e: HTMLElement, v: unknown): boolean {
  const s = JSON.stringify(v);
  if (sigs.get(e) === s) return false;
  sigs.set(e, s);
  return true;
}

// ---------- sidebar ----------

const rows = new Map<string, HTMLElement>();
const tilde = (p: string) => (p.toLowerCase().startsWith(cfg.home.toLowerCase()) ? "~" + p.slice(cfg.home.length) : p);

/** Panes in different directories each get a line, like cmux does. */
function places(w: Workspace) {
  const seen = new Map<string, { text: string; pr: NonNullable<Surface["git"]>["pr"] }>();
  for (const p of w.panes) for (const s of p.surfaces) {
    if (s.kind !== "terminal" || !s.cwd) continue;
    const branch = s.git ? s.git.branch + (s.git.dirty ? "*" : "") + " • " : "";
    seen.set(s.cwd.toLowerCase(), { text: branch + tilde(s.cwd), pr: s.git?.pr ?? null });
  }
  return [...seen.values()].slice(0, 3);
}

function drawSidebar() {
  keyed(list, rows, state.workspaces, (w) => w.id, makeRow, (e, w) => {
    const surfaces = w.panes.flatMap((p) => p.surfaces);
    const agents = surfaces.map((s) => s.agent?.lifecycle);
    const agent = agents.includes("needsInput") ? "needs" : agents.includes("running") ? "running" : "";
    const view = {
      t: w.title, sel: w.id === state.selected, n: w.unread, note: w.latest_notification, agent, pin: w.pinned, color: w.color,
      desc: w.description, pl: places(w), ports: [...new Set(surfaces.flatMap((s) => s.ports))].sort((a, b) => a - b).slice(0, 6),
      st: w.status, pr: w.progress ?? surfaces.map((s) => s.progress).filter((x) => x !== null).map((value) => ({ value, label: null }))[0], log: w.log,
    };
    if (e.querySelector("input") || !changed(e, view)) return;
    e.classList.toggle("on", view.sel);
    e.setAttribute("aria-selected", String(view.sel));
    e.style.setProperty("--tag", w.color ?? "transparent");
    const prs = [...new Map(view.pl.filter((p) => p.pr).map((p) => [p.pr!.url, p.pr!])).values()];
    fill(e,
      h("div.head", {},
        view.n ? h("span.badge", {}, String(view.n)) : agent === "running" ? h("span.spin", { title: "Claude is working" }) : null,
        h("span.name", {}, w.title), w.pinned ? icon("pin", 11) : null,
        h("button.shut", { "aria-label": "Close workspace", title: tip("Close workspace", "closeWorkspace"), onclick: (ev: Event) => { ev.stopPropagation(); closeWorkspace(w); } }, icon("x", 11))),
      agent === "needs" ? h("div.needs", {}, "Needs input") : null,
      w.description ? h("div.desc", {}, w.description) : null,
      view.note ? h("div.note", {}, view.note) : agent === "running" ? h("div.note", {}, "Running") : null,
      ...w.status.map((s) => h("div.status", { style: s.color ? `color:${s.color}` : "" }, `${s.icon && s.icon.length <= 2 ? s.icon + " " : ""}${s.value}`)),
      view.log ? h("div.status." + (view.log.level === "error" ? "bad" : "log"), {}, view.log.message) : null,
      view.pr ? h("div.bar" + (view.pr.value < 0 ? ".busy" : ""), { title: view.pr.label ?? "" }, h("i", { style: `width:${Math.max(0, view.pr.value) * 100}%` })) : null,
      ...view.pl.map((p) => h("div.path", { title: p.text }, p.text)),
      prs.length || view.ports.length ? h("div.links", {},
        ...prs.map((p) => h("a." + p.state.toLowerCase(), { title: p.url, onclick: (ev: Event) => { ev.stopPropagation(); link(p.url); } }, `#${p.number} ${p.state.toLowerCase()}`)),
        ...view.ports.map((p) => h("a", { title: `Open localhost:${p}`, onclick: (ev: Event) => { ev.stopPropagation(); link(`http://localhost:${p}`, w.id); } }, `:${p}`))) : null,
    );
  });
  const n = state.notifications.filter((x) => !x.is_read).length;
  if (changed(bell, n)) {
    bell.querySelector(".count")?.remove();
    if (n) bell.append(h("span.count", {}, n > 99 ? "99+" : String(n)));
    bell.setAttribute("aria-label", n ? `Notifications, ${n} unread` : "Notifications");
    void win.setTitle(n ? `(${n}) Manifold` : "Manifold").catch(() => {});
  }
}

function makeRow(w: Workspace): HTMLElement {
  const id = w.id;
  const get = () => state.workspaces.find((x) => x.id === id);
  const e = h("div.ws", {
    role: "option",
    oncontextmenu: (ev: MouseEvent) => { ev.preventDefault(); const x = get(); if (x) workspaceMenu(x, ev.clientX, ev.clientY); },
    ondblclick: () => renameWorkspace(id),
    onauxclick: (ev: MouseEvent) => { const x = get(); if (ev.button === 1 && x) closeWorkspace(x); },
    onpointerdown: (ev: PointerEvent) => {
      if (ev.button !== 0 || (ev.target as HTMLElement).closest("button,a,input")) return;
      quiet("workspace.select", { workspace_id: id });
      dragRow(ev, e, id);
    },
  });
  return e;
}

function dragRow(start: PointerEvent, e: HTMLElement, id: string) {
  let to = -1;
  track(start, 5, (ev) => {
    e.classList.add("dragging");
    const all = [...list.children] as HTMLElement[];
    to = all.filter((x) => x !== e).findIndex((x) => { const r = x.getBoundingClientRect(); return ev.clientY < r.top + r.height / 2; });
    all.forEach((x) => x.classList.remove("before", "after"));
    const rest = all.filter((x) => x !== e);
    if (to >= 0) rest[to].classList.add("before");
    else { to = rest.length; rest.at(-1)?.classList.add("after"); }
  }, (moved) => {
    [...list.children].forEach((x) => x.classList.remove("before", "after", "dragging"));
    if (moved && to >= 0) quiet("workspace.reorder", { workspace_id: id, index: to });
  });
}

/** Follow the pointer until release; `move` only fires once it has travelled `slack` pixels. */
function track(start: PointerEvent, slack: number, move: (e: PointerEvent) => void, end: (moved: boolean) => void) {
  let moved = false;
  const m = (e: PointerEvent) => {
    if (!moved && Math.hypot(e.clientX - start.clientX, e.clientY - start.clientY) < slack) return;
    moved = true;
    move(e);
  };
  const u = () => {
    removeEventListener("pointermove", m);
    removeEventListener("pointerup", u);
    removeEventListener("pointercancel", u);
    end(moved);
  };
  addEventListener("pointermove", m);
  addEventListener("pointerup", u);
  addEventListener("pointercancel", u);
}

function dragSidebar(start: PointerEvent) {
  start.preventDefault();
  (start.target as HTMLElement).setPointerCapture(start.pointerId);
  track(start, 0, (e) => { sidebarW = Math.max(160, Math.min(e.clientX, innerWidth * 0.5)); draw(); }, () => { localStorage.sidebarW = String(sidebarW); });
}

function edit(e: HTMLElement, value: string, save: (v: string) => void) {
  const input = h("input.rename", { value, spellcheck: false });
  let done = false;
  const end = (ok: boolean) => {
    if (done) return;
    done = true;
    const v = input.value;
    input.remove();
    sigs.delete(e);
    if (ok && v !== value) save(v);
    draw();
    focusView();
  };
  input.addEventListener("keydown", (k) => { k.stopPropagation(); if (k.key === "Enter") end(true); if (k.key === "Escape") end(false); });
  input.addEventListener("blur", () => end(true));
  input.addEventListener("pointerdown", (p) => p.stopPropagation());
  input.addEventListener("dblclick", (p) => p.stopPropagation());
  (e.querySelector(".name") ?? e).replaceChildren(input);
  input.focus();
  input.select();
}
function renameWorkspace(id: string) {
  const e = rows.get(id);
  const w = state.workspaces.find((x) => x.id === id);
  if (!e || !w) return;
  if (!sidebarOn) run("toggleSidebar");
  edit(e, w.title, (t) => quiet("workspace.rename", { workspace_id: id, title: t }));
}

function busy(list: Surface[]) { return list.filter((s) => s.agent?.lifecycle === "running").length; }
function closeWorkspace(w: Workspace) {
  const go = () => quiet("workspace.close", { workspace_id: w.id });
  const n = busy(w.panes.flatMap((p) => p.surfaces));
  if (n) confirmBox(`Close “${w.title}”?`, `${n === 1 ? "A Claude session is" : `${n} Claude sessions are`} still working in it.`, "Close workspace", go);
  else go();
}
function closeSurface(s: Surface) {
  const go = () => quiet("surface.close", { surface_id: s.id });
  if (busy([s])) confirmBox("Close this tab?", "Claude is still working in it.", "Close tab", go);
  else go();
}

const COLORS: [string, string][] = [["Red", "#e5534b"], ["Orange", "#e0823d"], ["Yellow", "#d4a72c"], ["Green", "#57ab5a"], ["Blue", "#539bf5"], ["Purple", "#b083f0"]];
function workspaceMenu(w: Workspace, x: number, y: number) {
  const p = { workspace_id: w.id };
  menu(x, y, [
    { label: "Rename", hint: hint("renameWorkspace"), run: () => renameWorkspace(w.id) },
    { label: w.pinned ? "Unpin" : "Pin to top", run: () => quiet("workspace.update", { ...p, pinned: !w.pinned }) },
    { label: "Color…", run: () => menu(x, y, [
      ...COLORS.map(([label, color]) => ({ label, run: () => quiet("workspace.update", { ...p, color }) })),
      { label: "None", run: () => quiet("workspace.update", { ...p, color: null }) }]) },
    { label: "Mark as read", run: () => quiet("notification.mark_read", p) },
    { label: "Copy path", run: () => void navigator.clipboard.writeText(w.current_directory) },
    null,
    { label: "Close workspace", hint: hint("closeWorkspace"), danger: true, run: () => closeWorkspace(w) },
  ]);
}
function shellMenu(x: number, y: number, pane?: string) {
  menu(x, y, cfg.shells.map((shell) => ({
    label: `New ${{ powershell: "PowerShell", pwsh: "PowerShell 7", cmd: "Command Prompt", bash: "Git Bash", wsl: "WSL" }[shell] ?? shell}`,
    run: () => pane ? quiet("surface.create", { shell, pane_id: pane, focus: true }) : quiet("workspace.create", { shell, focus: true }),
  })));
}

const ago = (t: number) => { const s = (Date.now() - t) / 1000; return s < 60 ? "now" : s < 3600 ? `${Math.floor(s / 60)}m` : s < 86400 ? `${Math.floor(s / 3600)}h` : `${Math.floor(s / 86400)}d`; };

// ---------- Claude sessions ----------

const sessionRows = new Map<string, HTMLElement>();
const openSession = (id: string) => void api("claude.open", { session_id: id }).catch((e) => message(String(e), true));

function makeSession(x: Session): HTMLElement {
  const id = x.id;
  const get = () => state.sessions.find((s) => s.id === id);
  const rename = () => edit(e, get()?.title ?? "", (title) => quiet("claude.rename", { session_id: id, title }));
  const e = h("div.sess", {
    role: "option", tabindex: "0",
    onclick: (ev: MouseEvent) => { if (!(ev.target as HTMLElement).closest("input")) openSession(id); },
    onkeydown: (ev: KeyboardEvent) => { if (ev.key === "Enter" && ev.target === e) openSession(id); },
    oncontextmenu: (ev: MouseEvent) => {
      ev.preventDefault();
      menu(ev.clientX, ev.clientY, [
        { label: get()?.surface_id ? "Go to session" : "Reopen session", run: () => openSession(id) },
        { label: "Rename", run: rename },
        null,
        { label: "Remove from list", run: () => quiet("claude.forget", { session_id: id }) }]);
    },
  });
  return e;
}

function drawSessions() {
  const shut = localStorage.sessions === "off";
  past.hidden = !state.sessions.length;
  past.classList.toggle("shut-list", shut);
  past.firstElementChild!.setAttribute("aria-expanded", String(!shut));
  const here = focused()?.id;
  keyed(sessions, sessionRows, shut ? [] : state.sessions, (s) => s.id, makeSession, (e, s) => {
    const on = !!s.surface_id && s.surface_id === here;
    const view = [s.title, s.lifecycle, on, ago(s.at), s.cwd];
    if (e.querySelector("input") || !changed(e, view)) return;
    e.classList.toggle("on", on);
    e.classList.toggle("live", !!s.surface_id);
    e.setAttribute("aria-selected", String(on));
    const what = s.lifecycle === "running" ? "Working" : s.lifecycle === "needsInput" ? "Needs input" : s.surface_id ? "Open" : "Closed, click to reopen";
    e.title = `${s.title}\n${tilde(s.cwd)}\n${what}`;
    fill(e, s.lifecycle === "running" ? h("span.spin") : h("i." + (s.lifecycle === "needsInput" ? "ask" : s.surface_id ? "open" : "closed")),
      h("span.name", {}, s.title || "New session"), h("time", {}, ago(s.at)));
  });
}
setInterval(() => { if (cfg) drawSessions(); }, 60000);

function toggleNotes() {
  const box = h("div.notes", { role: "dialog", "aria-label": "Notifications" });
  const n = state.notifications;
  const close = panel(box);
  box.append(
    h("div.nhead", {}, h("b", {}, "Notifications"),
      n.length ? h("button", { onclick: () => { close(); quiet("notification.clear"); } }, "Clear all") : null),
    ...n.map((x) => h("button.item" + (x.is_read ? "" : ".new"), { onclick: () => { close(); quiet("notification.open", { id: x.id }); } },
      h("div.nline", {}, h("b", {}, x.title), h("time", {}, ago(x.created_at))),
      x.subtitle ? h("div.sub", {}, x.subtitle) : null, x.body ? h("div.nbody", {}, x.body) : null, h("div.where", {}, x.tab_title ?? ""))),
    n.length ? "" : h("div.none", {}, "Nothing yet. When an agent needs you, it shows up here."));
  (box.querySelector("button.item") as HTMLElement | null)?.focus();
}

// ---------- panes ----------

interface PaneEl extends HTMLElement { tabs: HTMLElement; map: Map<string, HTMLElement> }
const panes = new Map<string, PaneEl>();
const views = new Map<string, HTMLElement>();
const dividers = new Map<string, HTMLElement>();
const TABS_H = 32;
const TOOL_H = 34;
let rects = new Map<string, Rect>();

function makePane(p: Pane): PaneEl {
  const id = p.id;
  const act = (method: string, extra = {}) => () => {
    const s = state.workspaces.flatMap((w) => w.panes).find((x) => x.id === id)?.selected;
    quiet(method, { pane_id: id, surface_id: method === "surface.create" ? undefined : s, focus: true, ...extra });
  };
  const tabs = h("div.tabs", { role: "tablist", ondblclick: (e: Event) => { if (e.target === tabs) act("surface.create")(); } });
  const e = h("section.pane", {}, h("div.strip", {}, tabs,
    h("div.acts", {},
      h("button.icon", { "aria-label": "New terminal tab", title: tip("New terminal tab", "newSurface"), onclick: act("surface.create"), oncontextmenu: (ev: MouseEvent) => { ev.preventDefault(); shellMenu(ev.clientX, ev.clientY, id); } }, icon("terminal")),
      h("button.icon", { "aria-label": "New browser tab", title: "New browser tab", onclick: act("surface.create", { type: "browser" }) }, icon("globe")),
      h("button.icon", { "aria-label": "Split right", title: tip("Split right", "splitRight"), onclick: act("surface.split", { direction: "right" }) }, icon("right")),
      h("button.icon", { "aria-label": "Split down", title: tip("Split down", "splitDown"), onclick: act("surface.split", { direction: "down" }) }, icon("down")),
      h("button.icon.tuck", { "aria-label": "Minimize pane", title: tip("Minimize pane", "minimizePane"), onclick: () => quiet("pane.minimize", { pane_id: id }) }, icon("min")))),
    h("div.ring", { onanimationend: (ev: Event) => (ev.target as HTMLElement).classList.remove("flash") })) as unknown as PaneEl;
  e.tabs = tabs;
  e.map = new Map();
  e.addEventListener("pointerdown", () => { if (current()?.focused_pane !== id) quiet("pane.focus", { pane_id: id }); });
  return e;
}

function makeTab(s: Surface): HTMLElement {
  const id = s.id;
  const get = () => state.workspaces.flatMap((w) => w.panes).flatMap((p) => p.surfaces).find((x) => x.id === id);
  const e = h("div.tab", {
    role: "tab",
    onauxclick: (ev: MouseEvent) => { const x = get(); if (ev.button === 1 && x) closeSurface(x); },
    ondblclick: () => edit(e, get()?.title ?? "", (title) => quiet("surface.rename", { surface_id: id, title })),
    oncontextmenu: (ev: MouseEvent) => {
      ev.preventDefault();
      const x = get();
      if (!x) return;
      menu(ev.clientX, ev.clientY, [
        { label: "Rename", run: () => edit(e, x.title, (title) => quiet("surface.rename", { surface_id: id, title })) },
        { label: "Move to split right", run: () => quiet("surface.split_off", { surface_id: id, direction: "right", focus: true }) },
        { label: "Move to split down", run: () => quiet("surface.split_off", { surface_id: id, direction: "down", focus: true }) },
        { label: "Move to new workspace", run: () => quiet("pane.break", { surface_id: id }) },
        null,
        { label: "Close tab", hint: hint("closeSurface"), danger: true, run: () => closeSurface(x) }]);
    },
    onpointerdown: (ev: PointerEvent) => {
      if (ev.button !== 0 || (ev.target as HTMLElement).closest("button,input")) return;
      ev.stopPropagation();
      quiet("surface.focus", { surface_id: id });
      dragTab(ev, e, id);
    },
  });
  return e;
}

function dragTab(start: PointerEvent, e: HTMLElement, id: string) {
  let release: (() => void) | null = null;
  let drop: (() => void) | null = null;
  const mark = h("div.drop");
  track(start, 6, (ev) => {
    release ??= hold();
    e.classList.add("dragging");
    stage.append(mark);
    drop = null;
    mark.style.display = "none";
    const row = (document.elementFromPoint(ev.clientX, ev.clientY) as HTMLElement | null)?.closest<HTMLElement>(".ws");
    [...list.children].forEach((x) => x.classList.toggle("target", x === row));
    if (row) {
      const ws = [...rows].find(([, x]) => x === row)?.[0];
      drop = () => quiet("surface.move", { surface_id: id, target_workspace_id: ws });
      return;
    }
    const o = stage.getBoundingClientRect();
    const [x, y] = [ev.clientX - o.x, ev.clientY - o.y];
    const hit = [...rects].find(([, r]) => x >= r.x && x < r.x + r.w && y >= r.y && y < r.y + r.h);
    if (!hit) return;
    const [pane, r] = hit;
    const show = (q: Rect) => { mark.style.cssText = `left:${q.x}px;top:${q.y}px;width:${q.w}px;height:${q.h}px`; };
    if (y < r.y + TABS_H) {
      const others = [...panes.get(pane)!.tabs.children].filter((t) => t !== e);
      let i = others.findIndex((t) => { const b = t.getBoundingClientRect(); return ev.clientX < b.left + b.width / 2; });
      if (i < 0) i = others.length;
      const edge = i < others.length ? others[i].getBoundingClientRect().left : others.at(-1)?.getBoundingClientRect().right ?? o.x + r.x;
      show({ x: edge - o.x - 1, y: r.y, w: 2, h: TABS_H });
      drop = () => quiet("surface.move", { surface_id: id, target_pane_id: pane, index: i, focus: true });
      return;
    }
    const z: Zone = zone(r, x, y);
    const half = { left: { ...r, w: r.w / 2 }, right: { ...r, x: r.x + r.w / 2, w: r.w / 2 }, up: { ...r, h: r.h / 2 }, down: { ...r, y: r.y + r.h / 2, h: r.h / 2 }, center: r }[z];
    show(half);
    const target = state.workspaces.flatMap((w) => w.panes).find((p) => p.id === pane)!.selected;
    drop = () => z === "center"
      ? quiet("surface.move", { surface_id: id, target_pane_id: pane, focus: true })
      : quiet("surface.split_off", { surface_id: id, target_surface_id: target, direction: z, focus: true });
  }, () => {
    mark.remove();
    e.classList.remove("dragging");
    [...list.children].forEach((x) => x.classList.remove("target"));
    release?.();
    drop?.();
  });
}

function drawPanes() {
  const w = current();
  const area = { x: 0, y: 0, w: stage.clientWidth, h: stage.clientHeight };
  const laid = w ? place(w.zoomed ? { type: "pane", pane: w.focused_pane } : w.layout, area) : { panes: new Map<string, Rect>(), dividers: [] };
  rects = laid.panes;
  const shown = w ? w.panes.filter((p) => rects.has(p.id)) : [];

  keyed(stage, panes, shown, (p) => p.id, makePane, (e, p) => {
    const r = rects.get(p.id)!;
    e.style.cssText = `left:${r.x}px;top:${r.y}px;width:${r.w}px;height:${r.h}px`;
    const sel = p.surfaces.find((s) => s.id === p.selected);
    e.classList.toggle("focused", p.id === w!.focused_pane && rects.size > 1);
    e.classList.toggle("unread", !!sel?.unread);
    keyed(e.tabs, e.map, p.surfaces, (s) => s.id, makeTab, (t, s) => {
      const view = [s.title, s.id === p.selected, s.unread, s.kind, s.agent?.lifecycle, s.loading];
      if (t.querySelector("input") || !changed(t, view)) return;
      t.classList.toggle("on", s.id === p.selected);
      t.setAttribute("aria-selected", String(s.id === p.selected));
      t.title = s.title;
      fill(t,
        s.loading || s.agent?.lifecycle === "running" ? h("span.spin") : icon(s.kind === "browser" ? "globe" : "terminal", 13),
        h("span.name", {}, s.title),
        h("span.end", {}, s.unread ? h("span.dot") : null,
          h("button.shut", { "aria-label": "Close tab", onclick: () => { const x = p.surfaces.find((y) => y.id === s.id); if (x) closeSurface(x); } }, icon("x", 11))));
      if (s.id === p.selected) t.scrollIntoView({ block: "nearest", inline: "nearest" });
    });
  });

  // Surfaces sit beside the panes, not inside, so moving one never rebuilds its terminal.
  const visible = shown.map((p) => ({ s: p.surfaces.find((s) => s.id === p.selected)!, r: rects.get(p.id)! })).filter((v) => v.s);
  const all = new Map(state.workspaces.flatMap((x) => x.panes).flatMap((p) => p.surfaces).map((s) => [s.id, s]));
  for (const [id, v] of views) {
    if (!all.has(id)) { terms.get(id)?.dispose(); terms.delete(id); v.remove(); views.delete(id); }
    else if (!visible.some((x) => x.s.id === id)) { v.style.display = "none"; terms.get(id)?.hide(); }
  }
  for (const { s, r } of visible) {
    let v = views.get(s.id);
    if (!v) { v = s.kind === "browser" ? makeBrowser(s) : h("div.view"); views.set(s.id, v); stage.append(v); }
    v.style.cssText = `left:${r.x}px;top:${r.y + TABS_H}px;width:${r.w}px;height:${r.h - TABS_H}px`;
    v.classList.toggle("dim", !!w && rects.size > 1 && focused()?.id !== s.id);
    if (s.kind === "browser") { updateBrowser(v, s); continue; }
    let t = terms.get(s.id);
    if (!t) {
      t = new Term(s.id, sized(), { onKey, onLink: (url, e) => { if (e.ctrlKey) link(url); }, onFocus: (id) => { if (focused()?.id !== id) quiet("surface.focus", { surface_id: id }); } });
      terms.set(s.id, t);
      v.append(t.el);
      wire(t, s.id);
    }
    drawAgents(v, s.subagents ?? [], () => t.refit());
    t.setAgent(!!s.agent);
    t.show();
    const old = v.querySelector(".exited");
    if (s.exited === null) old?.remove();
    else if (!old) v.append(h("div.exited", {}, h("p", {}, `The shell closed right after starting (code ${s.exited}).`),
      h("div.row", {}, h("button", { onclick: () => quiet("surface.close", { surface_id: s.id }) }, "Close"), h("button.primary", { onclick: () => quiet("surface.respawn", { surface_id: s.id }) }, "Try again"))));
  }

  for (const [id, d] of dividers) if (!laid.dividers.some((x) => x.id === id)) { d.remove(); dividers.delete(id); }
  for (const d of laid.dividers) {
    let e = dividers.get(d.id);
    if (!e) {
      const id = d.id;
      e = h("div.divider", {
        onpointerdown: (ev: PointerEvent) => {
          ev.preventDefault();
          (ev.target as HTMLElement).setPointerCapture(ev.pointerId);
          const ws = state.selected;
          track(ev, 0, (m) => {
            const now = place(current()!.layout, { x: 0, y: 0, w: stage.clientWidth, h: stage.clientHeight }).dividers.find((x) => x.id === id);
            if (!now) return;
            const o = stage.getBoundingClientRect();
            const ratio = ((now.row ? m.clientX - o.x : m.clientY - o.y) - now.origin) / now.size;
            void invoke("set_ratio", { workspace: ws, split: id, ratio });
          }, () => {});
        },
        ondblclick: () => quiet("workspace.equalize_splits"),
      });
      dividers.set(d.id, e);
      stage.append(e);
    }
    e.className = "divider " + (d.row ? "v" : "h");
    e.style.cssText = `left:${d.rect.x}px;top:${d.rect.y}px;width:${d.rect.w}px;height:${d.rect.h}px`;
  }
  placeBrowsers(visible);
}

const sized = () => ({ ...cfg.config, terminal: { ...cfg.config.terminal, fontSize: Math.max(6, cfg.config.terminal.fontSize + fontDelta) } });

function wire(t: Term, id: string) {
  t.el.addEventListener("contextmenu", (e) => {
    e.preventDefault();
    const sel = t.xt.getSelection();
    menu(e.clientX, e.clientY, [
      ...(sel ? [{ label: "Copy", hint: hint("copy"), run: () => void navigator.clipboard.writeText(sel) }] : []),
      { label: "Paste", hint: hint("paste"), run: () => void navigator.clipboard.readText().then((s) => { t.xt.paste(s); t.xt.focus(); }) },
      { label: "Select all", run: () => t.xt.selectAll() },
      { label: "Clear", hint: hint("clear"), run: () => clear(id) },
      null,
      { label: "Split right", hint: hint("splitRight"), run: () => run("splitRight") },
      { label: "Split down", hint: hint("splitDown"), run: () => run("splitDown") },
      { label: "Open browser here", hint: hint("openBrowser"), run: () => run("openBrowser") },
    ]);
  });
  t.el.addEventListener("paste", (e) => {
    // A picture has no text to type. Claude Code reads it from the clipboard on Alt+V.
    if (e.clipboardData && !e.clipboardData.types.includes("text/plain") && e.clipboardData.files.length) {
      e.preventDefault();
      e.stopPropagation();
      void invoke("input", { surface: id, data: "\x1bv" });
    }
  }, true);
}

// ---------- browser panes ----------

function makeBrowser(s: Surface): HTMLElement {
  const id = s.id;
  const go = (verb: string) => () => quiet(`browser.${verb}`, { surface_id: id });
  const input = h("input.address", {
    spellcheck: false, "aria-label": "Address", placeholder: "Search or enter an address",
    onfocus: () => input.select(),
    onkeydown: (e: KeyboardEvent) => {
      e.stopPropagation();
      if (e.key === "Escape") { input.value = input.dataset.url ?? ""; focusView(); }
      if (e.key !== "Enter") return;
      const v = input.value.trim();
      if (!v) return;
      const isUrl = /^[a-z][a-z0-9+.-]*:/i.test(v) || /^(localhost|\[|\d+\.\d+\.\d+\.\d+)/i.test(v) || (/^\S+\.\S+$/.test(v) && !v.endsWith("."));
      void api("browser.navigate", { surface_id: id, url: isUrl ? v : cfg.config.browser.search + encodeURIComponent(v) }).catch((x) => message(String(x), true));
      void invoke("focus_browser", { surface: id });
    },
  });
  return h("div.view.browser", {}, h("div.toolbar", {},
    h("button.icon", { "aria-label": "Back", onclick: go("back") }, icon("back")),
    h("button.icon", { "aria-label": "Forward", onclick: go("forward") }, icon("fwd")),
    h("button.icon", { "aria-label": "Reload", onclick: go("reload") }, icon("reload")),
    input,
    h("button.icon", { "aria-label": "Open in your browser", title: "Open in your browser", onclick: () => void invoke("open_external", { url: input.dataset.url ?? "" }).catch(() => {}) }, icon("external")),
    h("button.icon", { "aria-label": "Developer tools", title: "Developer tools", onclick: go("devtools") }, icon("terminal"))));
}
function updateBrowser(v: HTMLElement, s: Surface) {
  const input = v.querySelector<HTMLInputElement>(".address")!;
  const url = s.url === "about:blank" ? "" : s.url;
  if (input.dataset.url !== url) {
    input.dataset.url = url;
    if (document.activeElement !== input) input.value = url;
  }
}
let lastPlaces = "";
function placeBrowsers(visible: { s: Surface; r: Rect }[]) {
  const o = stage.getBoundingClientRect();
  // The inset leaves room for the ring and for grabbing the divider.
  const places = overlayOpen() ? [] : visible.filter((v) => v.s.kind === "browser").map(({ s, r }) => ({
    surface: s.id, x: o.x + r.x + 3, y: o.y + r.y + TABS_H + TOOL_H, w: r.w - 6, h: r.h - TABS_H - TOOL_H - 3,
  }));
  const sig = JSON.stringify(places);
  if (sig === lastPlaces) return;
  lastPlaces = sig;
  void invoke("place_browsers", { places }).catch((e) => message(String(e), true));
}
onOverlayChange(() => draw());

function link(url: string, ws?: string) {
  if (!/^https?:/i.test(url)) return;
  if (!cfg.config.browser.openLinksInApp) return void invoke("open_external", { url });
  const w = state.workspaces.find((x) => x.id === (ws ?? state.selected));
  // Reuse the browser pane that is already open here.
  const pane = w?.panes.find((p) => p.surfaces.some((s) => s.kind === "browser"));
  if (pane) quiet("surface.create", { type: "browser", url, pane_id: pane.id, focus: true });
  else quiet("browser.open_split", { url, workspace_id: w?.id, focus: true });
  if (ws) quiet("workspace.select", { workspace_id: ws });
}

// ---------- focus ----------

let lastFocus = "";
function focusView() {
  const s = focused();
  if (!s || overlayOpen()) return;
  if (s.kind === "terminal") terms.get(s.id)?.xt.focus();
  else if (!s.url || s.url === "about:blank") views.get(s.id)?.querySelector<HTMLInputElement>(".address")?.focus();
  else void invoke("focus_browser", { surface: s.id });
}
function syncFocus() {
  const s = focused();
  if (!s || s.id === lastFocus) return;
  const wasBrowser = lastFocus && views.get(lastFocus)?.classList.contains("browser");
  lastFocus = s.id;
  if (document.activeElement?.matches("input:not(.address)")) return;
  if (s.kind === "terminal" && wasBrowser) void invoke("focus_browser", { surface: null }).then(focusView);
  else focusView();
}

// ---------- actions ----------

function clear(id: string) {
  quiet("surface.clear_history", { surface_id: id });
}
function font(d: number | null) {
  fontDelta = d === null ? 0 : Math.max(-7, Math.min(30, fontDelta + d));
  localStorage.fontDelta = String(fontDelta);
  terms.forEach((t) => t.applyConfig(sized()));
}

function run(a: Action) {
  const s = focused();
  const dir = (p: string) => a.slice(p.length).toLowerCase();
  switch (a) {
    case "newWorkspace": return quiet("workspace.create", { focus: true });
    case "closeWorkspace": { const w = current(); if (w) closeWorkspace(w); return; }
    case "renameWorkspace": return renameWorkspace(state.selected);
    case "nextWorkspace": return quiet("workspace.next");
    case "previousWorkspace": return quiet("workspace.previous");
    case "lastWorkspace": return quiet("workspace.last");
    case "toggleSidebar": sidebarOn = !sidebarOn; localStorage.sidebar = sidebarOn ? "on" : "off"; draw(); focusView(); return;
    case "newSurface": return quiet("surface.create", { focus: true });
    case "closeSurface": if (s) closeSurface(s); return;
    case "nextSurface": return quiet("surface.next");
    case "previousSurface": return quiet("surface.previous");
    case "splitRight": return quiet("surface.split", { direction: "right", focus: true });
    case "splitDown": return quiet("surface.split", { direction: "down", focus: true });
    case "focusLeft": case "focusRight": case "focusUp": case "focusDown": return quiet("pane.focus", { direction: dir("focus") });
    case "resizeLeft": case "resizeRight": case "resizeUp": case "resizeDown": {
      // Push the edge on that side; at the window's edge, pull the opposite one instead.
      const d = dir("resize");
      const back = { left: "right", right: "left", up: "down", down: "up" }[d]!;
      return void api("pane.resize", { direction: d, amount: 3 }).catch(() => quiet("pane.resize", { direction: back, amount: -3 }));
    }
    case "equalizeSplits": return quiet("workspace.equalize_splits");
    case "zoomPane": return quiet("pane.zoom");
    case "minimizePane": return void api("pane.minimize").catch(() => message("This is the only pane"));
    case "flash": if (s) flash(s.id); return;
    case "openBrowser": return quiet("browser.open_split", { focus: true });
    case "notifications": return toggleNotes();
    case "jumpToUnread": return void api("notification.jump_to_unread").catch(() => message("Nothing unread"));
    case "commandPalette": return openPalette();
    case "find": return find();
    case "clear": if (s) clear(s.id); return;
    case "copy": { const t = s && terms.get(s.id)?.xt; if (t?.hasSelection()) void navigator.clipboard.writeText(t.getSelection()); return; }
    case "paste": return;
    case "fontLarger": return font(1);
    case "fontSmaller": return font(-1);
    case "fontReset": return font(null);
    case "settings": return void invoke("open_config").catch((e) => message(String(e), true));
    case "reloadConfig": return void api("config.reload").then(() => message("Settings reloaded")).catch((e) => message(String(e), true));
  }
}

const LABELS: Partial<Record<Action, string>> = {
  jumpToUnread: "Jump to latest unread", flash: "Flash focused pane", zoomPane: "Zoom pane", find: "Find in terminal",
  settings: "Open settings file", reloadConfig: "Reload settings", newSurface: "New tab", closeSurface: "Close tab",
  nextSurface: "Next tab", previousSurface: "Previous tab", clear: "Clear terminal", openBrowser: "Open browser in split",
};
function openPalette() {
  const words = (a: string) => { const t = a.replace(/([A-Z])/g, " $1").toLowerCase(); return t[0].toUpperCase() + t.slice(1); };
  const skip = new Set<Action>(["commandPalette", "copy", "paste"]);
  const items: Item[] = [
    ...cfg.config.commands.map((c) => ({ label: c.name, hint: c.command.slice(0, 40), run: () => quiet("surface.create", { command: c.command, focus: true }) })),
    ...state.workspaces.filter((w) => w.id !== state.selected).map((w) => ({ label: `Go to ${w.title}`, hint: tilde(w.current_directory), run: () => quiet("workspace.select", { workspace_id: w.id }) })),
    ...state.sessions.map((s) => ({ label: `Claude: ${s.title}`, hint: tilde(s.cwd), run: () => openSession(s.id) })),
    ...(Object.keys(DEFAULTS) as Action[]).filter((a) => !skip.has(a)).map((a) => ({ label: LABELS[a] ?? words(a), hint: hint(a), run: () => run(a) })),
  ];
  palette(items, "Type a command or workspace");
}

function find() {
  const s = focused();
  const t = s && terms.get(s.id);
  const v = s && views.get(s.id);
  if (!t || !v) return;
  const old = v.querySelector<HTMLInputElement>(".find input");
  if (old) return old.select();
  const count = h("span.count");
  const deco = { matchBackground: "#5a4a1f", matchOverviewRuler: "#d4a72c", activeMatchBackground: "#b8862b", activeMatchColorOverviewRuler: "#ffffff" };
  const go = (back: boolean, incremental = false) => { back ? t.search.findPrevious(input.value, { decorations: deco }) : t.search.findNext(input.value, { decorations: deco, incremental }); };
  const sub = t.search.onDidChangeResults((r) => { count.textContent = input.value ? (r.resultCount ? `${r.resultIndex + 1}/${r.resultCount}` : "0/0") : ""; });
  const end = () => { sub.dispose(); t.search.clearDecorations(); bar.remove(); t.xt.focus(); };
  const input = h("input", {
    placeholder: "Find", "aria-label": "Find", spellcheck: false, oninput: () => go(true, true),
    onkeydown: (e: KeyboardEvent) => { e.stopPropagation(); if (e.key === "Enter") go(!e.shiftKey); if (e.key === "Escape") end(); },
  });
  const bar = h("div.find", {}, input, count, h("button.icon", { "aria-label": "Close find", onclick: end }, icon("x", 12)));
  v.append(bar);
  input.focus();
}

/** Returns false when the terminal should not see the key. */
function onKey(e: KeyboardEvent): boolean {
  if (e.type !== "keydown") return true;
  const c = comboOf(e);
  const s = focused();
  const t = s && terms.get(s.id)?.xt;
  // The browser's own paste event carries the text, so let it happen.
  if (c === "ctrl+v" || keys.get(c) === "paste") return false;
  if (c === "ctrl+c" && t?.hasSelection()) {
    void navigator.clipboard.writeText(t.getSelection());
    t.clearSelection();
    e.preventDefault();
    return false;
  }
  if (c === "shift+enter" && s) {
    e.preventDefault();
    void invoke("input", { surface: s.id, data: "\x1b\r" });
    return false;
  }
  return !isShortcut(c);
}
function isShortcut(c: string): boolean {
  return keys.has(c) || /^(ctrl|alt)\+[1-9]$/.test(c);
}
function press(c: string): boolean {
  const n = /^(ctrl|alt)\+([1-9])$/.exec(c);
  if (n) {
    const i = Number(n[2]);
    if (n[1] === "ctrl") {
      const w = i === 9 ? state.workspaces.at(-1) : state.workspaces[i - 1];
      if (w) quiet("workspace.select", { workspace_id: w.id });
    } else {
      const l = focusedPane()?.surfaces ?? [];
      const x = i === 9 ? l.at(-1) : l[i - 1];
      if (x) quiet("surface.focus", { surface_id: x.id });
    }
    return true;
  }
  const a = keys.get(c);
  if (!a || a === "paste") return false;
  if (overlayOpen()) closeOverlay();
  run(a);
  return true;
}
addEventListener("keydown", (e) => {
  if (press(comboOf(e))) { e.preventDefault(); e.stopPropagation(); return; }
  // Keep web-view keys such as F5 from reloading the interface.
  if (["F5", "F7"].includes(e.key) || (e.ctrlKey && ["r", "p", "g", "j"].includes(e.key.toLowerCase()) && !(e.target as HTMLElement).closest(".term"))) e.preventDefault();
}, true);
addEventListener("contextmenu", (e) => { if (!(e.target as HTMLElement).closest("input")) e.preventDefault(); });

function flash(id: string) {
  const p = state.workspaces.flatMap((w) => w.panes).find((x) => x.selected === id);
  const ring = p && panes.get(p.id)?.querySelector<HTMLElement>(".ring");
  if (!ring) return;
  ring.classList.remove("flash");
  void ring.offsetWidth;
  ring.classList.add("flash");
}

// ---------- drawing ----------

/** Minimized panes, one button each. Clicking one brings it back and focuses it. */
function drawDock(w: Workspace | undefined) {
  const small = w?.panes.filter((p) => p.minimized) ?? [];
  const view = small.map((p) => { const s = p.surfaces.find((x) => x.id === p.selected)!; return { id: p.id, title: s.title, kind: s.kind, unread: p.surfaces.some((x) => x.unread), more: p.surfaces.length - 1 }; });
  if (!changed(dock, view)) return;
  fill(dock, ...view.map((v) => h("button.chip", {
    title: `Bring back ${v.title}`,
    onclick: () => quiet("pane.focus", { pane_id: v.id }),
    onauxclick: (e: MouseEvent) => { if (e.button === 1) state.workspaces.flatMap((x) => x.panes).find((p) => p.id === v.id)?.surfaces.forEach(closeSurface); },
  }, icon(v.kind === "browser" ? "globe" : "terminal", 12), h("span.name", {}, v.more ? `${v.title} +${v.more}` : v.title), v.unread ? h("span.dot") : null)));
}

function draw() {
  document.body.classList.toggle("noside", !sidebarOn);
  side.style.width = `${sidebarW}px`;
  const w = current();
  title.textContent = w?.title ?? "";
  drawDock(w);
  drawSidebar();
  drawSessions();
  drawPanes();
  syncFocus();
}

async function loadConfig() {
  cfg = await api<ConfigReply>("config.get");
  keys = bindings(cfg.config.shortcuts.bindings);
  const combos = [...keys].filter(([, a]) => !["paste", "copy", "find", "clear"].includes(a)).map(([k]) => k);
  for (let i = 1; i <= 9; i++) combos.push(`ctrl+${i}`, `alt+${i}`);
  void invoke("set_shortcuts", { keys: combos });
  document.documentElement.style.setProperty("--bg", cfg.config.terminal.theme.background ?? "#1e1e1e");
  terms.forEach((t) => t.applyConfig(sized()));
  toggleBtn.title = tip("Hide sidebar", "toggleSidebar");
  showBtn.title = tip("Show sidebar", "toggleSidebar");
  bell.title = tip("Notifications", "notifications");
  newBtn.title = tip("New workspace", "newWorkspace") + ". Right-click to pick a shell.";
  if (cfg.error) message(cfg.error, true);
}

async function main() {
  await loadConfig();
  await Promise.all([
    listen<Snapshot>("state", (e) => { state = e.payload; draw(); }),
    listen<{ surface_id: string }>("flash", (e) => flash(e.payload.surface_id)),
    listen<{ surface_id: string }>("clear", (e) => terms.get(e.payload.surface_id)?.xt.clear()),
    listen<{ surface_id: string }>("respawned", (e) => void terms.get(e.payload.surface_id)?.attach()),
    listen("config", () => void loadConfig().then(draw)),
    listen<string>("shortcut", (e) => { void invoke("focus_browser", { surface: null }).then(() => press(e.payload)); }),
    listen("close-requested", () => {
      const n = busy(state.workspaces.flatMap((w) => w.panes).flatMap((p) => p.surfaces));
      const quit = () => void invoke("quit");
      if (n) confirmBox("Quit Manifold?", `${n === 1 ? "A Claude session is" : `${n} Claude sessions are`} still working. ${n === 1 ? "It" : "They"} will stop now and resume when you reopen Manifold.`, "Quit", quit);
      else quit();
    }),
  ]);
  state = await invoke<Snapshot>("snapshot");
  new ResizeObserver(() => draw()).observe(stage);
  addEventListener("focus", () => { if (document.activeElement === document.body) focusView(); });
  await document.fonts.ready;
  draw();
}
void main().catch((e) => message(`Manifold could not start its interface: ${e}`, true));
