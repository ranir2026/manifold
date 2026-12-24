import { expect, test } from "vitest";
import { clock, lines } from "../agents";
import { place, zone } from "../layout";
import { bindings, comboOf, DEFAULTS, normalize, pretty } from "../shortcuts";
import type { Subagent } from "../types";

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

test("subagent strip", () => {
  const a = (id: string, state: Subagent["state"]): Subagent => ({ id, name: id, kind: "", state, now: "", steps: [], task: "", result: "", started: 0, ended: null });
  expect(lines([], false)).toEqual({ shown: [], summary: null, height: 0 });
  const busy = lines([a("1", "done"), a("2", "running")], false);
  expect([busy.shown.map((x) => x.id), busy.summary, busy.height]).toEqual([["1", "2"], null, 53]);
  const over = [a("1", "done"), a("2", "stopped")];
  expect([lines(over, false).shown.length, lines(over, false).height, lines(over, true).height]).toEqual([0, 31, 75]);
  expect(lines(over, false).summary).toBe("2 subagents finished, 1 stopped early");
  // More than fit: the working ones come first and the height stops growing.
  const many = lines([..."123456"].map((n) => a(n, n === "6" ? "running" : "done")), false);
  expect([many.shown[0].id, many.height]).toEqual(["6", 119]);
  expect([clock(9400), clock(75000), clock(3661000)]).toEqual(["0:09", "1:15", "1:01:01"]);
});
