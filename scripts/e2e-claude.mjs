// Uses the real Claude Code. Costs one very short Haiku turn. Run it on purpose, not in a loop.
import { mkdirSync, readFileSync, existsSync, statSync } from "node:fs";
import { homedir } from "node:os";
import { join } from "node:path";
import { assert, shots, sleep, suite } from "./e2e.mjs";

const settings = join(homedir(), ".claude", "settings.json");
const stamp = () => (existsSync(settings) ? readFileSync(settings, "utf8") : "");
const before = stamp();

await suite("claude", { profile: process.argv[2] ?? "debug", config: { terminal: { shell: "powershell" }, notifications: { desktop: false } } }, {
  "the shim comes first and passes arguments through": async (a) => {
    await a.until("prompt", async () => (await a.cmux(["read-screen"])).includes("PS "));
    await a.cmux(["send", "(Get-Command claude).Source; claude --version\\n"]);
    await a.until("version", async () => /\d+\.\d+\.\d+ \(Claude Code\)/.test(await a.cmux(["read-screen"])));
    const t = (await a.cmux(["read-screen"])).replace(/\n/g, "");
    assert(t.includes("data\\bin\\claude.exe"), t);
  },
  "a turn moves the sidebar from running to done": async (a) => {
    const dir = join(a.dir, "proj");
    mkdirSync(dir);
    const me = (await a.rpc("surface.current")).surface_ref;
    await a.cmux(["send", "--paste", `cd '${dir}'; claude -p "Reply with exactly: pong" --model haiku`]);
    await a.cmux(["send-key", "enter"]);
    await a.cmux(["new-split", "right", "--focus", "true"]);
    await a.until("running", async () => (await a.rpc("surface.list")).surfaces[0].agent?.lifecycle === "running", 40000);
    await a.shot(join(shots, "claude-running.png"));
    await a.until("done", async () => (await a.rpc("notification.list")).notifications.length > 0, 60000);
    const n = (await a.rpc("notification.list")).notifications[0];
    console.log("     ", JSON.stringify([n.title, n.subtitle, n.body]));
    assert(n.surface_ref === me && n.subtitle === "Completed in proj" && /pong/i.test(n.body), JSON.stringify(n));
    await a.until("ring", () => a.js(`document.querySelectorAll(".pane.unread").length === 1`));
    await sleep(300);
    await a.shot(join(shots, "claude-done.png"));
    await a.until("agent cleared at the prompt", async () => !(await a.rpc("surface.list")).surfaces[0].agent);
  },
  "the user's Claude settings are untouched": async () => assert(stamp() === before, "settings.json changed"),
});
