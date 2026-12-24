// Unused panes minimize by themselves in the real app. Needs the window in front for a few seconds.
import { assert, sleep, suite } from "./e2e.mjs";

const hidden = async (a) => (await a.rpc("pane.list")).panes.filter((p) => p.minimized).map((p) => p.selected_surface_ref).join();
await suite("tidy", { profile: process.argv[2] ?? "debug", config: { terminal: { shell: "powershell" }, notifications: { desktop: false }, panes: { minimizeEmptyAfter: 3, minimizeFinishedAfter: 7 } } }, {
  "an empty shell goes first, a finished one later, a running one stays": async (a) => {
    await a.mfld(["new-split", "right"]);
    await a.mfld(["new-split", "right", "--command", "echo hello"]);
    await a.mfld(["new-split", "right", "--command", "ping -t localhost"]);
    await a.until("the window to be in front", async () => (await a.rpc("system.tree")).windows[0].active === true, 5000);
    await a.until("the empty one", async () => (await hidden(a)) === "surface:2", 15000);
    await a.until("the finished one", async () => (await hidden(a)).split(",").sort().join() === "surface:2,surface:3", 15000);
    await sleep(5000);
    assert((await hidden(a)).split(",").length === 2, "a pane in use was minimized");
  },
  "it comes back when something runs in it": async (a) => {
    await a.mfld(["send", "--surface", "surface:3", "ping -t localhost\\n"]);
    await a.until("back", async () => (await hidden(a)) === "surface:2");
  },
  "it also works while a page has the focus": async (a) => {
    await a.mfld(["browser", "open", "data:text/html,<h1>hi</h1>", "--focus", "true"]);
    await sleep(500);
    await a.mfld(["new-split", "down", "--surface", "surface:1"]);
    await a.until("minimized", async () => (await hidden(a)).includes("surface:6"), 15000);
  },
});
