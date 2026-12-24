// The session list and phone access with real Claude: two one-word Haiku answers. It connects to
// Remote Control, so the test session appears in the account's list. Run it on purpose.
import { join } from "node:path";
import { assert, root, shots, sleep, suite } from "./e2e.mjs";

const rows = (a) => a.js(`[...document.querySelectorAll(".sess")].map((e) => ({ title: e.querySelector(".name").textContent, live: e.classList.contains("live"), on: e.classList.contains("on") }))`);
const screen = (a) => a.mfld(["read-screen"]);
/** Asks Claude itself; the footer looks much the same before it has connected. */
const connected = async (a) => {
  await sleep(4000);
  await a.mfld(["send", "/remote-control"]);
  await sleep(500);
  await a.mfld(["send-key", "enter"]);
  await a.until("Remote Control to be on already", async () => (await screen(a)).includes("Disconnect this session"), 8000);
  await a.mfld(["send-key", "escape"]);
  await sleep(300);
};
let before;
await suite("phone", { profile: process.argv[2] ?? "debug", config: { terminal: { shell: "powershell" }, notifications: { desktop: false }, automation: { phoneAccess: true } } }, {
  "a new session connects and gets a smart title": async (a) => {
    await a.until("prompt", async () => (await screen(a)).includes("PS "));
    assert((await rows(a)).length === 0, "not empty");
    await a.mfld(["send", "--paste", `cd '${root}'; claude 'This is about speeding up slow Rust builds. Reply with exactly: pong' --model haiku`]);
    await a.mfld(["send-key", "enter"]);
    await a.until("listed", async () => (await rows(a)).length === 1, 30000);
    await a.until("a title from Claude", async () => !/^This is about/.test((await rows(a))[0].title), 30000);
    await a.until("turn over", async () => (await a.rpc("claude.list")).sessions[0].lifecycle === "idle", 30000);
    before = (await rows(a))[0].title;
    console.log(`      title: ${before}`);
    await sleep(800);
    await a.shot(join(shots, "sessions.png"));
    await connected(a);
  },
  "phone notifications are off in it": async (a) => {
    await a.mfld(["send", "/config"]);
    await sleep(500);
    await a.mfld(["send-key", "enter"]);
    await sleep(1200);
    await a.mfld(["send", "push when"]);
    await sleep(800);
    const lines = (await screen(a)).split("\n").filter((l) => /push when/i.test(l));
    console.log(lines.map((l) => "      " + l.trim()).join("\n"));
    await a.shot(join(shots, "phone-config.png"));
    const on = lines.filter((l) => /Push when (Claude|actions)/.test(l));
    assert(on.length === 2 && on.every((l) => /false|off/i.test(l)), "not both off");
    for (let i = 0; i < 3; i++) { await a.mfld(["send-key", "escape"]); await sleep(300); }
  },
  "closed, it stays listed and a click reopens it": async (a) => {
    await a.mfld(["new-workspace", "--name", "other", "--focus", "true"]);
    await a.mfld(["close-workspace", "--workspace", "workspace:1"]);
    await a.until("closed", async () => { const r = await rows(a); return r.length === 1 && !r[0].live && r[0].title === before; });
    await a.shot(join(shots, "sessions-closed.png"));
    await a.click(".sess");
    await a.click(".sess");
    await a.until("open again", async () => { const r = await rows(a); return r.length === 1 && r[0].live && r[0].on; }, 30000);
    assert((await a.rpc("workspace.list")).workspaces.length === 2, "opened twice");
    await a.until("the old talk", async () => (await screen(a)).includes("pong"), 15000);
    await connected(a);
    await sleep(800);
    await a.shot(join(shots, "sessions-reopened.png"));
  },
});
