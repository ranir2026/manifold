// The strip that says what each subagent is doing. Simulated transcripts first; then, with
// `real` as the second argument, real Claude with two short Haiku subagents that only read.
import { appendFileSync, mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { assert, root, shots, sleep, suite } from "./e2e.mjs";

const strip = (a) => a.js(`[...document.querySelectorAll(".agents button")].map((b) => b.innerText.replace(/\\s*\\n\\s*/g, " | "))`);
const rows = (a) => a.js(`document.querySelectorAll(".agents .agent").length`);
const tests = {
  "a line for each, details on click, folds when done": async (a) => {
    await a.until("prompt", async () => (await a.mfld(["read-screen"])).includes("PS "));
    await sleep(400);
    const id = (await a.rpc("surface.current")).surface_id;
    const tall = (await a.rpc("surface.health")).size.rows;
    const main = join(a.dir, "s.jsonl");
    const dir = join(a.dir, "s", "subagents");
    mkdirSync(dir, { recursive: true });
    const hook = (event, prompt = "") => a.rpc("agent.hook", { event, surface_id: id, payload: { prompt, session_id: "0199b0b8-5a1e-7d43-9d0f-3a8f4f1f2c11", transcript_path: main } });
    const add = (n, v) => appendFileSync(join(dir, `agent-${n}.jsonl`), JSON.stringify(v) + "\n");
    const meta = (n, v) => writeFileSync(join(dir, `agent-${n}.meta.json`), JSON.stringify({ agentType: "Explore", ...v }));
    const use = (n, name, input) => add(n, { type: "assistant", message: { stop_reason: "tool_use", content: [{ type: "tool_use", name, input }] } });
    await hook("session-start");
    await hook("prompt-submit");
    const names = { a1: "Explain what the project does", a2: "List the biggest files", a3: "Find TODOs and unfinished work" };
    for (const [n, description] of Object.entries(names)) { meta(n, { description }); add(n, { type: "user", message: { content: `${description}, in detail.` } }); await sleep(20); }
    use("a1", "Read", { file_path: "C:\\p\\README.md" });
    use("a2", "Bash", { command: "ls -S", description: "List files by size" });
    use("a3", "Grep", { pattern: "TODO|FIXME" });
    await a.until("three lines", async () => (await strip(a)).length === 3 && (await strip(a))[2].includes("Searching for “TODO|FIXME”"));
    assert((await a.rpc("surface.list")).surfaces.length === 1, "opened a pane");
    await a.until("terminal gives way", async () => (await a.rpc("surface.health")).size.rows < tall);
    await a.click('.agents [data-id="a3"]');
    await a.until("details", () => a.js(`document.querySelector(".peek")?.innerText.includes("Find TODOs and unfinished work, in detail.")`));
    use("a3", "Read", { file_path: "C:\\p\\main.rs" });
    await a.until("details stay live", () => a.js(`document.querySelector(".peek")?.innerText.includes("Reading main.rs")`));
    await a.shot(join(shots, "subagents.png"));
    await a.click(".xterm-screen");
    await a.until("details away", () => a.js(`!document.querySelector(".peek")`));
    meta("a1", { description: names.a1, finished: true });
    add("a2", { type: "assistant", message: { stop_reason: "end_turn", content: [{ type: "text", text: "main.ts is the biggest at 780 lines." }] } });
    await a.until("a result in the line", async () => (await strip(a))[1]?.includes("main.ts is the biggest"));
    await a.shot(join(shots, "subagents-mixed.png"));
    meta("a3", { description: names.a3, finished: true });
    await a.until("one line", async () => { const s = await strip(a); return s.length === 1 && s[0].startsWith("3 subagents finished"); });
    await a.shot(join(shots, "subagents-done.png"));
    await hook("prompt-submit", "<task-notification>\n<task-id>a3</task-id>");
    await sleep(1600);
    assert((await strip(a)).length === 1, "a report cleared the strip");
    await a.click(".agents .sum");
    await a.until("unfolds", async () => (await rows(a)) === 3);
    await sleep(50);
    await hook("prompt-submit");
    await a.until("gone with the next message", async () => (await strip(a)).length === 0);
    await a.until("terminal full again", async () => (await a.rpc("surface.health")).size.rows === tall);
    await hook("session-end");
  },
};
if (process.argv[3] === "real") tests["real subagents"] = async (a) => {
  const ask = "Start two subagents in parallel. One reads README.md in this folder and explains in five sentences what the project is. The other reads LICENSE and explains it in five sentences. Then answer with one sentence.";
  await a.mfld(["send", "--paste", `cd '${root}'; claude '${ask}' --model haiku --allowedTools Read Agent`]);
  await a.mfld(["send-key", "enter"]);
  await a.until("two lines", async () => (await rows(a)) === 2, 60000);
  await a.until("their work", async () => (await strip(a)).some((t) => /Reading (README\.md|LICENSE)/.test(t)), 40000);
  console.log((await strip(a)).map((x) => "      " + x).join("\n"));
  await a.shot(join(shots, "subagents-real.png"));
  await a.until("folded", async () => (await strip(a))[0]?.startsWith("2 subagents finished"), 90000);
  await a.until("turn over", async () => (await a.rpc("surface.list")).surfaces[0].agent?.lifecycle === "idle", 60000);
  await sleep(500);
  await a.until("all reports in", async () => /README[^]*LICENSE/.test(await a.mfld(["read-screen", "--scrollback"])), 30000);
  await sleep(2500);
  assert((await strip(a)).length === 1, "gone before the next message");
  await a.shot(join(shots, "subagents-real-done.png"));
  await a.mfld(["send", "Reply with exactly: pong"]);
  await a.mfld(["send-key", "enter"]);
  await a.until("cleared", async () => (await strip(a)).length === 0, 30000);
};
await suite("subagents", { profile: process.argv[2] ?? "debug", config: { terminal: { shell: "powershell" }, notifications: { desktop: false } } }, tests);
