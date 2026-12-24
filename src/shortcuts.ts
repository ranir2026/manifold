/** cmux's macOS shortcuts moved to Windows: Cmd becomes Ctrl+Shift, so Ctrl+letter still reaches the shell. */
export const DEFAULTS = {
  newWorkspace: "ctrl+shift+n",
  closeWorkspace: "ctrl+alt+w",
  renameWorkspace: "ctrl+shift+r",
  nextWorkspace: "ctrl+shift+pagedown",
  previousWorkspace: "ctrl+shift+pageup",
  lastWorkspace: "ctrl+shift+backspace",
  toggleSidebar: "ctrl+shift+b",
  newSurface: "ctrl+shift+t",
  closeSurface: "ctrl+shift+w",
  nextSurface: "ctrl+tab",
  previousSurface: "ctrl+shift+tab",
  splitRight: "ctrl+shift+d",
  splitDown: "ctrl+shift+e",
  focusLeft: "ctrl+alt+arrowleft",
  focusRight: "ctrl+alt+arrowright",
  focusUp: "ctrl+alt+arrowup",
  focusDown: "ctrl+alt+arrowdown",
  resizeLeft: "alt+shift+arrowleft",
  resizeRight: "alt+shift+arrowright",
  resizeUp: "alt+shift+arrowup",
  resizeDown: "alt+shift+arrowdown",
  equalizeSplits: "ctrl+shift+=",
  zoomPane: "ctrl+shift+enter",
  minimizePane: "ctrl+shift+m",
  flash: "ctrl+shift+h",
  openBrowser: "ctrl+shift+l",
  notifications: "ctrl+shift+i",
  jumpToUnread: "ctrl+shift+u",
  commandPalette: "ctrl+shift+p",
  find: "ctrl+shift+f",
  clear: "ctrl+shift+k",
  copy: "ctrl+shift+c",
  paste: "ctrl+shift+v",
  fontLarger: "ctrl+=",
  fontSmaller: "ctrl+-",
  fontReset: "ctrl+0",
  settings: "ctrl+,",
  reloadConfig: "ctrl+shift+,",
} as const;

export type Action = keyof typeof DEFAULTS;

const CODES: Record<string, string> = {
  Equal: "=", Minus: "-", Comma: ",", Period: ".", BracketLeft: "[", BracketRight: "]", Slash: "/",
  Semicolon: ";", Quote: "'", Backquote: "`", Backslash: "\\", NumpadAdd: "=", NumpadSubtract: "-",
};

/** Physical keys, so Shift does not turn `=` into `+`. */
export function comboOf(e: Pick<KeyboardEvent, "code" | "key" | "ctrlKey" | "altKey" | "shiftKey">): string {
  const key = /^Key[A-Z]$/.test(e.code) ? e.code[3].toLowerCase()
    : /^(Digit|Numpad)\d$/.test(e.code) ? e.code.slice(-1)
    : CODES[e.code] ?? e.key.toLowerCase();
  return `${e.ctrlKey ? "ctrl+" : ""}${e.altKey ? "alt+" : ""}${e.shiftKey ? "shift+" : ""}${key}`;
}

export function normalize(s: string): string {
  const parts = s.toLowerCase().replace(/\s/g, "").split("+").filter(Boolean);
  const key = s.endsWith("+") ? "=" : parts.pop() ?? "";
  const named: Record<string, string> = { left: "arrowleft", right: "arrowright", up: "arrowup", down: "arrowdown", esc: "escape" };
  const has = (...m: string[]) => m.some((x) => parts.includes(x));
  return `${has("ctrl", "control") ? "ctrl+" : ""}${has("alt") ? "alt+" : ""}${has("shift") ? "shift+" : ""}${named[key] ?? key}`;
}

/** combo -> action. An empty binding turns an action's shortcut off. */
export function bindings(user: Record<string, string>): Map<string, Action> {
  const map = new Map<string, Action>();
  for (const a of Object.keys(DEFAULTS) as Action[]) {
    if (user[a] === undefined) map.set(DEFAULTS[a], a);
  }
  for (const a of Object.keys(DEFAULTS) as Action[]) {
    if (user[a]) map.set(normalize(user[a]), a);
  }
  return map;
}

export function pretty(combo: string): string {
  const names: Record<string, string> = {
    ctrl: "Ctrl", alt: "Alt", shift: "Shift", arrowleft: "←", arrowright: "→", arrowup: "↑", arrowdown: "↓",
    pageup: "PgUp", pagedown: "PgDn", enter: "Enter", tab: "Tab", backspace: "Backspace",
  };
  return combo.split("+").map((p) => names[p] ?? p.toUpperCase()).join("+");
}
