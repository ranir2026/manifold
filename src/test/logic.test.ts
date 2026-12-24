import { expect, test } from "vitest";
import { place, zone } from "../layout";
import { bindings, comboOf, DEFAULTS, normalize, pretty } from "../shortcuts";

const k = (code: string, key: string, m = "") => comboOf({ code, key, ctrlKey: m.includes("c"), altKey: m.includes("a"), shiftKey: m.includes("s") });

test("panes tile the area exactly", () => {
  const r = place({ type: "split", id: "1", row: true, ratio: 0.5, a: { type: "pane", pane: "a" },
    b: { type: "split", id: "2", row: false, ratio: 0.3, a: { type: "pane", pane: "b" }, b: { type: "pane", pane: "c" } } }, { x: 0, y: 0, w: 1001, h: 700 });
  const [a, b, c] = ["a", "b", "c"].map((p) => r.panes.get(p)!);
  expect(a.w + 1 + b.w).toBe(1001);
  expect(b.h + 1 + c.h).toBe(700);
  expect(c.y).toBe(b.h + 1);
  expect(r.dividers).toHaveLength(2);
});

test("drop zones", () => {
  const r = { x: 100, y: 100, w: 400, h: 400 };
  expect(zone(r, 300, 300)).toBe("center");
  expect(zone(r, 110, 300)).toBe("left");
  expect(zone(r, 300, 490)).toBe("down");
});

test("key names ignore the shifted character", () => {
  expect(k("Equal", "+", "cs")).toBe("ctrl+shift+=");
  expect(k("KeyD", "D", "cs")).toBe("ctrl+shift+d");
  expect(k("Digit1", "!", "s")).toBe("shift+1");
  expect(k("ArrowLeft", "ArrowLeft", "ca")).toBe("ctrl+alt+arrowleft");
});

test("bindings", () => {
  expect(new Set(Object.values(DEFAULTS)).size).toBe(Object.keys(DEFAULTS).length);
  const b = bindings({ newWorkspace: "Shift+Ctrl+M", find: "" });
  expect(b.get("ctrl+shift+m")).toBe("newWorkspace");
  expect(b.has(DEFAULTS.newWorkspace)).toBe(false);
  expect(b.has(DEFAULTS.find)).toBe(false);
  expect(normalize("ctrl+alt+left")).toBe("ctrl+alt+arrowleft");
  expect(pretty("ctrl+shift+pagedown")).toBe("Ctrl+Shift+PgDn");
});

test("no default takes a plain Ctrl+letter from the shell", () => {
  for (const c of Object.values(DEFAULTS)) expect(c).not.toMatch(/^ctrl\+[a-z]$/);
});
