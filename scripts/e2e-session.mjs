import { execFileSync } from "node:child_process";
import { mkdirSync } from "node:fs";
import { join } from "node:path";
import { assert, shots, sleep, suite } from "./e2e.mjs";

await suite("session", { profile: process.argv[2] ?? "debug", config: { terminal: { shell: "powershell" }, notifications: { desktop: false } } }, {
  "sidebar shows branch, dirty mark and ports": async (a) => {
    const repo = join(a.dir, "repo");
    mkdirSync(repo);
    const git = (...x) => execFileSync("git", ["-C", repo, "-c", "user.name=t", "-c", "user.email=t@example.com", ...x], { stdio: "pipe" });
    git("init", "-q", "-b", "feature/x");
    await a.mfld(["new-workspace", "--name", "repo", "--cwd", repo, "--focus", "true"]);
    await a.until("branch", () => a.js(`document.querySelector(".ws.on .path")?.textContent.startsWith("feature/x •")`));
    execFileSync(process.execPath, ["-e", `require("fs").writeFileSync(${JSON.stringify(join(repo, "f.txt"))}, "x")`]);
    await a.until("dirty", () => a.js(`document.querySelector(".ws.on .path")?.textContent.startsWith("feature/x* •")`), 15000);
    await a.until("prompt", async () => (await a.mfld(["read-screen"])).includes("PS "));
    await a.mfld(["send", `node -e "require('http').createServer().listen(0,'127.0.0.1',function(){console.log('port='+this.address().port)})"\\n`]);
    let port;
    await a.until("server", async () => (port = /port=(\d+)/.exec(await a.mfld(["read-screen"]))?.[1]));
    await a.until("port link", () => a.js(`[...document.querySelectorAll(".ws.on .links a")].some((x) => x.textContent === ":${port}")`));
    await a.mfld(["send-key", "ctrl-c"]);
    await a.until("port gone", () => a.js(`!document.querySelector(".ws.on .links")`));
  },
  "inside a terminal the CLI knows where it is": async (a) => {
    await a.mfld(["send", "manifold notify --title Inside --body works; (manifold identify | ConvertFrom-Json).caller.surface_ref\\n"]);
    const me = (await a.rpc("surface.current")).surface_ref;
    await a.until("identify", async () => (await a.mfld(["read-screen"])).includes(`\n${me}`));
    const n = (await a.rpc("notification.list")).notifications.find((x) => x.title === "Inside");
    assert(n.surface_ref === me, "notified the wrong surface");
  },
  "a flood of output stays responsive": async (a) => {
    await a.mfld(["send", "1..30000 | % { \"line $_ \" + ('x' * 60) }; 'flood' + 'done'\\n"]);
    const t = Date.now();
    let worst = 0;
    await a.until("the end", async () => {
      const s = Date.now();
      await a.js("1");
      worst = Math.max(worst, Date.now() - s);
      return (await a.mfld(["read-screen"])).includes("flooddone");
    }, 45000);
    console.log(`     30k lines in ${Date.now() - t} ms, page pause at most ${worst} ms`);
    assert(worst < 600, `the page froze for ${worst} ms`);
    await a.until("rendered", () => a.js(`document.querySelectorAll(".xterm-screen canvas").length > 0`));
  },
  "quit and reopen brings it all back": async (a) => {
    await a.mfld(["new-split", "down", "--focus", "true"]);
    await a.until("prompt", async () => (await a.mfld(["read-screen"])).includes("PS "));
    await a.mfld(["send", "'remember' + 'me'\\n"]);
    await a.until("text", async () => (await a.mfld(["read-screen"])).includes("rememberme"));
    const before = (await a.rpc("system.tree")).windows[0].workspaces.map((w) => [w.title, w.panes.map((p) => p.surfaces.map((s) => s.current_directory))]);
    const size = () => a.js(`[screenX, screenY, innerWidth, innerHeight].join()`);
    const frame = await size();
    await a.quit();
    await a.start();
    assert((await size()) === frame, `window moved from ${frame} to ${await size()}`);
    const after = (await a.rpc("system.tree")).windows[0].workspaces.map((w) => [w.title, w.panes.map((p) => p.surfaces.map((s) => s.current_directory))]);
    assert(JSON.stringify(before) === JSON.stringify(after), `${JSON.stringify(before)}\n${JSON.stringify(after)}`);
    const text = await a.mfld(["read-screen", "--scrollback"]);
    assert(text.includes("rememberme") && text.includes("-- restored --"), text);
    await a.until("new prompt", async () => (await a.mfld(["read-screen"])).includes("PS "));
    await a.until("branch", () => a.js(`document.querySelector(".ws.on .path")?.textContent.startsWith("feature/x* •")`));
    await sleep(400);
    await a.shot(join(shots, "restored.png"));
  },
});
