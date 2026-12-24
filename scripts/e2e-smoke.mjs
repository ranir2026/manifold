import { join } from "node:path";
import { assert, shots, sleep, suite } from "./e2e.mjs";

await suite("smoke", { profile: process.argv[2] ?? "debug",}, {
  "draws a terminal": async (a) => {
    await a.until("a prompt", async () => (await a.mfld(["read-screen"])).includes(">"));
    await a.js(`document.querySelector(".xterm textarea").focus()`);
    await a.type("echo hi%OS%");
    await a.key("Enter", "Enter", "", "\r");
    await a.until("typed output", async () => (await a.mfld(["read-screen"])).includes("hiWindows_NT"));
    const { cols } = (await a.rpc("surface.health")).size;
    assert(cols > 100, `terminal is only ${cols} columns wide`);
  },
  "splits and lists": async (a) => {
    await a.key("KeyD", "D", "cs");
    await a.until("two panes", () => a.js(`document.querySelectorAll(".pane").length === 2`));
    await a.key("KeyE", "E", "cs");
    await a.until("three panes", () => a.js(`document.querySelectorAll(".pane").length === 3`));
    await a.mfld(["new-workspace", "--name", "second one", "--cwd", "C:\\Windows"]);
    await a.mfld(["notify", "--workspace", "workspace:2", "--title", "Hello", "--body", "Something finished over here"]);
    await a.mfld(["notify", "--surface", "surface:1", "--title", "Claude Code", "--body", "Needs a look"]);
    await sleep(700);
    console.log(await a.mfld(["tree"]));
    await a.shot(join(shots, "smoke.png"));
  },
});
