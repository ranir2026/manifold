// Claude's screen and resume, and Windows toasts. Sends no prompt, so it uses no tokens.
import { execFileSync } from "node:child_process";
import { mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { assert, shots, sleep, suite } from "./e2e.mjs";

const id = "0199b0b8-5a1e-7d43-9d0f-3a8f4f1f2c11";
const ps = (s) => execFileSync("powershell.exe", ["-NoProfile", "-Command", s], { encoding: "utf8" }).trim();
const history = `[void][Windows.UI.Notifications.ToastNotificationManager,Windows.UI.Notifications,ContentType=WindowsRuntime]; $h=[Windows.UI.Notifications.ToastNotificationManager]::History;`;

await suite("agents", { profile: process.argv[2] ?? "debug", config: { terminal: { shell: "powershell" }, notifications: { desktop: true } } }, {
  "claude's full-screen interface draws": async (a) => {
    const dir = join(a.dir, "proj");
    mkdirSync(dir);
    await a.until("prompt", async () => (await a.mfld(["read-screen"])).includes("PS "));
    await a.mfld(["send", `cd '${dir}'; claude\\n`]);
    await a.until("a screen", async () => /trust|Claude Code/i.test((await a.mfld(["read-screen"])).split("claude").slice(1).join("claude")), 20000);
    await a.until("the right folder", async () => (await a.mfld(["read-screen"])).includes("Trust this folder?") && !(await a.mfld(["read-screen"])).includes("Illegal characters"));
    await sleep(500);
    await a.shot(join(shots, "claude-screen.png"));
    await a.mfld(["send-key", "escape"]);
    await sleep(500);
    await a.mfld(["send-key", "ctrl-c"]);
    await sleep(300);
    await a.mfld(["send-key", "ctrl-c"]);
    await a.until("back at the prompt", async () => /PS [^\n]*>\s*$/.test(await a.mfld(["read-screen"])));
  },
  "a toast reaches Windows": async (a) => {
    // The pane being watched makes no toast, so aim at one that is not.
    await a.mfld(["new-workspace", "--name", "elsewhere"]);
    await a.mfld(["notify", "--workspace", "workspace:2", "--title", "manifold test", "--body", "Toast check"]);
    await a.until("toast in Windows' history", () => ps(`${history} ($h.GetHistory('Manifold.App') | ForEach-Object { $_.Content.InnerText }) -join '|'`).includes("manifold test"), 10000);
    ps(`${history} $h.Clear('Manifold.App')`);
  },
  "events stream": async (a) => {
    const seen = new Promise((ok) => {
      import("node:child_process").then(({ spawn }) => {
        const p = spawn(join(a.bin, "mfld.exe"), ["--socket", a.pipe, "events"]);
        let s = "";
        p.stdout.on("data", (d) => { s += d; if (s.includes("notification.created")) { p.kill(); ok(true); } });
      });
    });
    await sleep(300);
    await a.mfld(["notify", "--title", "evt", "--desktop", "false"]);
    assert(await Promise.race([seen, sleep(5000).then(() => false)]), "no event arrived");
  },
  "quitting with a busy agent asks, and reopening resumes it": async (a) => {
    await a.mfld(["select-workspace", "workspace:1"]);
    const s = (await a.rpc("surface.current")).surface_id;
    for (const event of ["session-start", "prompt-submit"]) await a.rpc("agent.hook", { event, surface_id: s, payload: { session_id: id } });
    await a.until("spinner", () => a.js(`!!document.querySelector(".ws.on .spin")`));
    await a.js(`document.querySelector(".caption .close").click()`);
    await a.until("question", () => a.js(`document.querySelector(".dialog h2")?.textContent === "Quit Manifold?"`));
    await a.shot(join(shots, "quit.png"));
    await a.js(`document.querySelector(".dialog .primary").click()`);
    await Promise.race([a.gone, sleep(15000).then(() => { throw new Error("did not quit"); })]);
    await a.start();
// Claude may clear the screen, so look for the process rather than the typed command.
    await a.until("claude --resume", () => Number(ps(`@(Get-CimInstance Win32_Process -Filter "Name='claude.exe'" | ? { $_.CommandLine -like '*--resume ${id}*' }).Count`)) > 0, 20000);
  },
  "a broken config keeps the app running and says why": async (a) => {
    writeFileSync(a.cfg, "{ nope");
    let said = "";
    await a.mfld(["config", "reload"]).catch((e) => { said = e.message; });
    assert(said.includes("manifold.json"), said);
    writeFileSync(a.cfg, `{ // fine\n "terminal": { "fontSize": 18, }, }`);
    await a.mfld(["config", "reload"]);
    await a.until("bigger font", async () => (await a.rpc("surface.health")).size.cols < 110);
  },
});
