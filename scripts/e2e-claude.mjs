// Uses the real Claude Code. Costs two short Haiku turns. Run it on purpose, not in a loop.
import { mkdirSync, readFileSync, existsSync, statSync } from "node:fs";
import { homedir } from "node:os";
import { join } from "node:path";
import { assert, root, shots, sleep, suite } from "./e2e.mjs";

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
  "mfld, manifold and cmux are the same command": async (a) => {
    await a.cmux(["send", "cls; foreach ($c in 'mfld','manifold','cmux') { \"$c -> $(& $c ping)\" }\\n"]);
    await a.until("three answers", async () => { const t = await a.cmux(["read-screen"]); return ["mfld", "manifold", "cmux"].every((c) => t.includes(`${c} -> PONG`)); });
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
  "asked to show something long-running, Claude opens a pane by itself": async (a) => {
    // One wide pane, in a folder Claude already trusts, so no trust question is answered here.
    for (const s of (await a.rpc("surface.list")).surfaces.slice(1)) await a.cmux(["close-surface", "--surface", s.ref ?? s.surface_ref ?? s.id]);
    const me = (await a.rpc("surface.current")).surface_ref;
    const cols = async () => (await a.rpc("surface.health", { surface_id: me })).size.cols;
    const wide = await cols();
    const prompt = "Run ping -t localhost so I can keep watching its output while we work. Reply in one sentence.";
    await a.cmux(["send", "--paste", `cd '${root}'; claude '${prompt}' --model haiku --allowedTools 'Bash(mfld:*)' 'PowerShell(mfld:*)'`]);
    await a.cmux(["send-key", "enter"]);
    await a.until("agent", async () => (await a.rpc("surface.list")).surfaces[0].agent, 40000);
    await a.until("shorter lines", async () => (await cols()) === Math.min(wide, 100));
    await a.until("a second pane", async () => (await a.rpc("pane.list")).panes.length === 2, 90000);
    const other = (await a.rpc("surface.list")).surfaces.map((s) => s.ref ?? s.surface_ref).find((r) => r !== me);
    await a.until("ping in it", async () => /Reply from/.test(await a.cmux(["read-screen", "--surface", other])), 20000);
    assert((await a.rpc("surface.current")).surface_ref === me, "focus moved");
    await a.until("done", async () => (await a.rpc("surface.list")).surfaces[0].agent?.lifecycle === "idle", 60000);
    await sleep(500);
    await a.shot(join(shots, "claude-panes.png"));
    console.log((await a.cmux(["read-screen", "--surface", me])).replace(/^/gm, "      "));
  },
  "the user's Claude settings are untouched": async () => assert(stamp() === before, "settings.json changed"),
});
