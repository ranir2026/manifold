// Real Claude with two real subagents: two short Haiku runs. Run it on purpose, not in a loop.
import { join } from "node:path";
import { assert, root, shots, sleep, suite } from "./e2e.mjs";

const list = async (a) => (await a.rpc("surface.list")).surfaces;
const views = async (a) => (await list(a)).filter((s) => s.subagent);
await suite("subagents", { profile: process.argv[2] ?? "debug", config: { terminal: { shell: "powershell" }, notifications: { desktop: false } } }, {
  "each subagent gets a live view beside the chat": async (a) => {
    await a.until("prompt", async () => (await a.cmux(["read-screen"])).includes("PS "));
    const ask = "Start two subagents in parallel. One reads README.md in this folder and explains in five sentences what the project is. The other reads LICENSE and explains it in five sentences. Then answer with one sentence.";
    // Reading only, in a folder Claude already trusts.
    await a.cmux(["send", "--paste", `cd '${root}'; claude '${ask}' --model haiku --allowedTools Read Agent`]);
    await a.cmux(["send-key", "enter"]);
    await a.until("two views", async () => (await views(a)).length === 2, 60000);
    const refs = (await views(a)).map((v) => v.ref);
    const read = (r) => a.cmux(["read-screen", "--surface", r, "--scrollback"]).catch(() => "");
    await a.until("their work", async () => (await Promise.all(refs.map(read))).every((t) => /Task: /.test(t) && /› Read/.test(t)), 40000);
    await a.shot(join(shots, "subagents.png"));
    assert((await a.rpc("surface.current")).surface_ref === "surface:1", "focus moved");
    await a.until("both finished", async () => (await views(a)).every((v) => v.subagent.done), 90000);
    await a.until("the finish line", async () => (await Promise.all(refs.map(read))).every((t) => t.includes("Finished.")), 10000);
    await sleep(300);
    await a.shot(join(shots, "subagents-done.png"));
    console.log((await read(refs[0])).replace(/^/gm, "      "));
  },
  "the next message clears them": async (a) => {
    await a.until("main turn over", async () => (await list(a))[0].agent?.lifecycle === "idle", 60000);
    await a.cmux(["send", "--surface", "surface:1", "Reply with exactly: pong"]);
    await a.cmux(["send-key", "--surface", "surface:1", "enter"]);
    await a.until("cleared", async () => (await views(a)).length === 0, 30000);
  },
});
