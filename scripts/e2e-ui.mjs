import { join } from "node:path";
import { assert, shots, sleep, suite } from "./e2e.mjs";

const count = (a, sel, n) => a.until(`${n} × ${sel}`, () => a.js(`document.querySelectorAll(${JSON.stringify(sel)}).length === ${n}`));
const tab = (a, i) => a.js(`(() => { const r = document.querySelectorAll(".tab")[${i}].getBoundingClientRect(); return [r.x + 30, r.y + 12]; })()`);
const pane = (a, i, fx, fy) => a.js(`(() => { const r = document.querySelectorAll(".pane")[${i}].getBoundingClientRect(); return [r.x + r.width * ${fx}, r.y + r.height * ${fy}]; })()`);
// The app knows first; the page follows a moment later, and only then do keys land there.
const typesInto = (a, i) => a.until(`keys to go to pane ${i}`, () => a.js(`(() => { const r = document.activeElement.closest(".view")?.getBoundingClientRect(), p = document.querySelectorAll(".pane")[${i}].getBoundingClientRect(); return !!r && Math.abs(r.x - p.x) < 2; })()`));
const ready = (a, s) => a.until(`prompt in ${s}`, async () => (await a.mfld(["read-screen", "--surface", s])).includes(">"));

await suite("ui", { profile: process.argv[2] ?? "debug",}, {
  "new tab, and switching tabs keeps each terminal's text": async (a) => {
    await ready(a, "surface:1");
    await a.mfld(["send", "--surface", "surface:1", "echo first%OS%\\n"]);
    await a.key("KeyT", "T", "cs");
    await count(a, ".tab", 2);
    await ready(a, "surface:2");
    await a.key("Digit1", "1", "a");
    await a.until("first tab on", () => a.js(`document.querySelectorAll(".tab")[0].classList.contains("on")`));
    assert((await a.mfld(["read-screen"])).includes("firstWindows_NT"), "text is gone");
  },
  "typing goes to the focused pane after a click": async (a) => {
    await a.key("KeyD", "D", "cs");
    await count(a, ".pane", 2);
    await ready(a, "surface:3");
    await a.click(".view:not([style*='display: none']) .xterm-screen");
    await a.until("focus", async () => (await a.rpc("surface.current")).surface_ref === "surface:1");
    await typesInto(a, 0);
    await a.type("echo clicked");
    await a.until("text", async () => (await a.mfld(["read-screen", "--surface", "surface:1"])).includes("echo clicked"));
    await a.key("KeyC", "c", "c");
    await a.key("ArrowRight", "ArrowRight", "ca");
    await a.until("focus moved", async () => (await a.rpc("surface.current")).surface_ref === "surface:3");
    await typesInto(a, 1);
    await a.type("echo keyed");
    await a.until("text", async () => (await a.mfld(["read-screen", "--surface", "surface:3"])).includes("echo keyed"));
    await a.key("KeyC", "c", "c");
  },
  "dragging the divider resizes both sides": async (a) => {
    const before = (await a.rpc("surface.health", { surface_id: "surface:1" })).size.cols;
    const from = await a.js(`(() => { const r = document.querySelector(".divider").getBoundingClientRect(); return [r.x, r.y + 200]; })()`);
    await a.drag(from, [from[0] - 200, from[1]]);
    await a.until("narrower", async () => (await a.rpc("surface.health", { surface_id: "surface:1" })).size.cols < before - 15);
  },
  "dropping a tab on an edge splits, on a tab bar joins": async (a) => {
    await a.drag(await tab(a, 1), await pane(a, 1, 0.5, 0.95));
    await count(a, ".pane", 3);
    assert((await a.mfld(["read-screen", "--surface", "surface:2"])).includes(">"), "moved terminal lost its screen");
    const from = await a.js(`(() => { const t = [...document.querySelectorAll(".pane")].at(-1).querySelector(".tab").getBoundingClientRect(); return [t.x + 30, t.y + 12]; })()`);
    const to = await tab(a, 0);
    await a.drag(from, [to[0] + 60, to[1]]);
    await count(a, ".pane", 2);
    await count(a, ".pane:first-of-type .tab", 2);
  },
  "zoom hides the other pane and comes back": async (a) => {
    await a.key("Enter", "Enter", "cs");
    await count(a, ".pane", 1);
    await a.key("Enter", "Enter", "cs");
    await count(a, ".pane", 2);
  },
  "minimizing makes a button, clicking it brings the pane back": async (a) => {
    const w = () => a.js(`document.querySelector(".pane").getBoundingClientRect().width`);
    const before = await w();
    await a.click(".pane:nth-of-type(2) .tuck");
    await count(a, ".pane", 1);
    await count(a, ".dock .chip", 1);
    assert((await w()) > before * 1.3, "the other pane did not take the space");
    assert(await a.js(`getComputedStyle(document.querySelector(".tuck")).display === "none"`), "the last pane can be minimized");
    await a.shot(join(shots, "minimized.png"));
    await a.click(".dock .chip");
    await count(a, ".pane", 2);
    await count(a, ".dock .chip", 0);
    await a.mfld(["focus-surface", "--surface", "surface:3"]);
  },
  "palette filters and runs": async (a) => {
    await a.key("KeyP", "P", "cs");
    await count(a, ".palette", 1);
    await a.type("new works");
    await a.until("filtered", () => a.js(`document.querySelector(".result.on span").textContent === "New workspace"`));
    await a.shot(join(shots, "palette.png"));
    await a.key("Enter", "Enter", "", "\r");
    await count(a, ".ws", 2);
    await count(a, ".palette", 0);
    await a.until("typing works after the palette", () => a.js(`document.activeElement?.classList.contains("xterm-helper-textarea")`));
  },
  "rename in the sidebar": async (a) => {
    await a.key("KeyR", "R", "cs");
    await count(a, ".ws input.rename", 1);
    await a.type("api server");
    await a.key("Enter", "Enter", "", "\r");
    await a.until("name", async () => (await a.mfld(["list-workspaces"])).includes("api server"));
    await a.until("row", () => a.js(`document.querySelector(".ws.on .name").textContent === "api server"`));
  },
  "sidebar shows status, progress, color and text safely": async (a) => {
    const ws = ["--workspace", "workspace:1"];
    await a.mfld(["set-status", ...ws, "build", "<img src=x onerror=window.pwned=1>", "--color", "#ff9500"]);
    await a.mfld(["set-progress", ...ws, "0.4"]);
    await a.mfld(["workspace-action", ...ws, "set-color", "#57ab5a"]);
    await a.until("status", () => a.js(`document.querySelector(".ws .status")?.textContent.startsWith("<img")`));
    assert(!(await a.js(`window.pwned`)), "status text ran as HTML");
    assert(await a.js(`document.querySelector(".ws .bar i").style.width === "40%"`), "progress");
  },
  "ring, badge, panel and jump to unread": async (a) => {
    await a.mfld(["notify", "--surface", "surface:3", "--title", "Claude Code", "--subtitle", "Permission", "--body", "Claude needs your permission to use Bash"]);
    await a.until("badge", () => a.js(`document.querySelector(".tools .count")?.textContent === "1"`));
    await a.key("KeyI", "I", "cs");
    await count(a, ".notes .item.new", 1);
    await a.shot(join(shots, "notifications.png"));
    await a.key("Escape", "Escape");
    await count(a, ".notes", 0);
    // Look at another pane of that workspace first: the ring must show on the right one.
    await a.mfld(["focus-surface", "--surface", "surface:1"]);
    await count(a, ".pane.unread", 1);
    assert(await a.js(`getComputedStyle(document.querySelector(".unread .ring")).opacity === "1"`), "ring is invisible");
    await a.key("KeyU", "U", "cs");
    await count(a, ".pane.unread", 0);
    assert((await a.rpc("surface.current")).surface_ref === "surface:3", "jumped to the wrong place");
  },
  "find in terminal": async (a) => {
    await a.mfld(["send", "for /L %i in (1,1,60) do @echo needle%i\\n"]);
    await a.until("output", async () => (await a.mfld(["read-screen"])).includes("needle60"));
    await a.key("KeyF", "F", "cs");
    await count(a, ".find input", 1);
    await a.type("needle1");
    await a.until("matches", () => a.js(`/\\d+\\/\\d+/.test(document.querySelector(".find .count").textContent)`));
    await a.key("Escape", "Escape");
    await count(a, ".find", 0);
  },
  "clear empties history": async (a) => {
    await a.key("KeyK", "K", "cs");
    await a.until("cleared", async () => !(await a.mfld(["read-screen", "--scrollback"])).includes("needle5\n"));
  },
  "copy and paste": async (a) => {
    // A stand-in, because the real clipboard belongs to whoever is using this computer.
    await a.js(`(() => { let text = "rem pasted text"; Object.defineProperty(navigator, "clipboard", { value: { readText: async () => text, writeText: async (s) => { text = s; window.copied = s; } } }); })()`);
    await a.mfld(["focus-surface", "--surface", "surface:1"]);
    await a.until("focus", async () => (await a.rpc("surface.current")).surface_ref === "surface:1");
    await a.until("prompt", async () => (await a.mfld(["read-screen"])).includes(">"));
    const box = await a.js(`(() => { const v = [...document.querySelectorAll(".view")].find((v) => v.style.display !== "none"); const r = v.querySelector(".xterm-screen").getBoundingClientRect(); return [r.x + 40, r.y + 40]; })()`);
    const open = () => a.js(`document.elementFromPoint(${box}).dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true, clientX: ${box[0]}, clientY: ${box[1]} }))`);
    const pick = (label) => a.js(`[...document.querySelectorAll(".menu button")].find((b) => b.textContent.startsWith("${label}")).click()`);
    await open();
    await a.shot(join(shots, "menu.png"));
    await pick("Paste");
    await a.until("pasted", async () => (await a.mfld(["read-screen"])).includes("rem pasted text"));
    await open();
    await pick("Select all");
    await a.key("KeyC", "c", "c");
    await a.until("copied", () => a.js(`(window.copied || "").includes("rem pasted text")`));
  },
  "font size keys and sidebar toggle": async (a) => {
    // One step may change only the height, since a cell is a whole number of pixels wide.
    const size = async () => { const s = (await a.rpc("surface.health")).size; return s.cols * s.rows; };
    const c = await size();
    await a.page("Input.dispatchKeyEvent", { type: "rawKeyDown", code: "Equal", key: "=", modifiers: 2, windowsVirtualKeyCode: 187 });
    await a.until("less fits", async () => (await size()) < c);
    await a.key("Digit0", "0", "c");
    await a.until("back", async () => (await size()) === c);
    await a.key("KeyB", "B", "cs");
    await a.until("hidden", () => a.js(`getComputedStyle(document.querySelector(".side")).display === "none"`));
    await a.key("KeyB", "B", "cs");
  },
  "closing the last pane leaves a fresh workspace": async (a) => {
    for (const w of ["workspace:1", "workspace:2"]) await a.mfld(["close-workspace", w]).catch(() => {});
    await count(a, ".ws", 1);
    await count(a, ".pane", 1);
  },
});
