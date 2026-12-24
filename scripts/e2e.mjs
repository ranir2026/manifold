// Drives the real app in an isolated profile: its own data folder, pipe and config.
// The user's session, settings and running app are never touched.
import { execFile, spawn } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";

export const root = resolve(import.meta.dirname, "..");
export const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

export class App {
  constructor({ profile = "debug", config = {}, port = 9300 + Math.floor(Math.random() * 500) } = {}) {
    this.bin = join(root, "target", profile);
    this.port = port;
    this.dir = mkdtempSync(join(tmpdir(), "manifold-e2e-"));
    this.pipe = `\\\\.\\pipe\\manifold-e2e-${process.pid}-${port}`;
    this.cfg = join(this.dir, "manifold.json");
    writeFileSync(this.cfg, JSON.stringify({ terminal: { shell: "cmd" }, notifications: { desktop: false }, ...config, automation: { phoneAccess: false, ...config.automation } }));
  }
  async start(extraEnv = {}) {
    const env = { ...process.env, MANIFOLD_DATA_DIR: join(this.dir, "data"), MANIFOLD_APP_PIPE: this.pipe, MANIFOLD_CONFIG_PATH: this.cfg,
      WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: `--remote-debugging-port=${this.port}`, ...extraEnv };
    this.proc = spawn(join(this.bin, "manifold-app.exe"), [], { env, stdio: "ignore", cwd: this.dir });
    this.gone = new Promise((r) => this.proc.once("exit", r));
    this.proc.once("error", (e) => { this.failed = e; });
    await this.until("the pipe", async () => (await this.mfld(["ping"])).trim() === "PONG", 20000);
    await this.until("the page", async () => {
      const pages = await (await fetch(`http://127.0.0.1:${this.port}/json`)).json();
      const p = pages.find((x) => x.url.includes("tauri.localhost") || x.url.includes("localhost:1437"));
      if (!p) return false;
      this.page = await connect(p.webSocketDebuggerUrl);
      return true;
    }, 20000);
    await this.until("the first pane", () => this.js(`!!document.querySelector(".pane .tab")`));
  }
  /** Run the real CLI, outside any Manifold terminal unless env says otherwise. */
  mfld(args, env = {}) {
    const clean = { ...process.env, MANIFOLD_SOCKET_PATH: this.pipe, ...env };
    for (const k of ["MANIFOLD_SURFACE_ID", "MANIFOLD_WORKSPACE_ID"]) if (!(k in env)) delete clean[k];
    return new Promise((ok, no) => {
      const p = execFile(join(this.bin, "mfld.exe"), args, { env: clean, maxBuffer: 1 << 26, timeout: 40000 }, (e, out, err) =>
        e ? no(new Error(`mfld ${args.join(" ")}: ${err || e.message}`)) : ok(out.replace(/\r\n/g, "\n")));
      p.stdin.end();
    });
  }
  async rpc(method, params = {}) { return JSON.parse(await this.mfld(["rpc", method, JSON.stringify(params)])); }
  async js(expression) {
    const r = await this.page("Runtime.evaluate", { expression, awaitPromise: true, returnByValue: true });
    if (r.exceptionDetails) throw new Error(r.exceptionDetails.exception?.description ?? r.exceptionDetails.text);
    return r.result.value;
  }
  async key(code, key, mods = "", text) {
    const modifiers = (mods.includes("a") ? 1 : 0) | (mods.includes("c") ? 2 : 0) | (mods.includes("s") ? 8 : 0);
    const vk = /^Key(.)$/.exec(code)?.[1].charCodeAt(0) ?? /^Digit(.)$/.exec(code)?.[1].charCodeAt(0) ?? { Enter: 13, Escape: 27, Tab: 9, ArrowLeft: 37, ArrowUp: 38, ArrowRight: 39, ArrowDown: 40 }[code] ?? 0;
    const e = { code, key, modifiers, windowsVirtualKeyCode: vk };
    await this.page("Input.dispatchKeyEvent", { type: text ? "keyDown" : "rawKeyDown", text, ...e });
    await this.page("Input.dispatchKeyEvent", { type: "keyUp", ...e });
  }
  async type(s) { await this.page("Input.insertText", { text: s }); }
  async mouse(type, x, y, button = "left") {
    await this.page("Input.dispatchMouseEvent", { type, x, y, button: type === "mouseMoved" && button === "none" ? "none" : button, buttons: type === "mouseReleased" ? 0 : button === "left" ? 1 : 0, clickCount: 1 });
  }
  async click(sel) {
    const p = await this.js(`(() => { const e = document.querySelector(${JSON.stringify(sel)}); if (!e) throw new Error("no " + ${JSON.stringify(sel)}); const r = e.getBoundingClientRect(); return [r.x + r.width / 2, r.y + r.height / 2]; })()`);
    await this.mouse("mousePressed", ...p);
    await this.mouse("mouseReleased", ...p);
  }
  async drag(from, to) {
    await this.mouse("mousePressed", ...from);
    for (let i = 1; i <= 6; i++) await this.mouse("mouseMoved", from[0] + ((to[0] - from[0]) * i) / 6, from[1] + ((to[1] - from[1]) * i) / 6);
    await sleep(60);
    await this.mouse("mouseReleased", ...to);
  }
  async shot(file) {
    const r = await this.page("Page.captureScreenshot", { format: "png" });
    writeFileSync(file, Buffer.from(r.data, "base64"));
  }
  async until(what, f, ms = 12000) {
    const end = Date.now() + ms;
    let last;
    for (;;) {
      if (this.failed) throw this.failed;
      try { if (await f()) return; last = undefined; } catch (e) { last = e; }
      if (Date.now() > end) throw new Error(`timed out waiting for ${what}${last ? `: ${last.message}` : ""}`);
      await sleep(60);
    }
  }
  /** Close the way a person does, so the session is saved. */
  async quit() {
    await this.js(`document.querySelector(".caption .close").click()`);
    await Promise.race([this.gone, sleep(15000).then(() => { throw new Error("the app did not quit"); })]);
  }
  async stop() {
    if (this.proc && this.proc.exitCode === null) { this.proc.kill(); await this.gone; }
    for (let i = 0; i < 20; i++) { try { rmSync(this.dir, { recursive: true, force: true }); return; } catch { await sleep(250); } }
  }
}

async function connect(url) {
  const ws = new WebSocket(url);
  await new Promise((ok, no) => { ws.onopen = ok; ws.onerror = no; });
  let n = 0;
  const wait = new Map();
  ws.onmessage = (m) => {
    const d = JSON.parse(m.data);
    if (!d.id) return;
    const [ok, no] = wait.get(d.id);
    wait.delete(d.id);
    d.error ? no(new Error(d.error.message)) : ok(d.result);
  };
  return (method, params = {}) => new Promise((ok, no) => { wait.set(++n, [ok, no]); ws.send(JSON.stringify({ id: n, method, params })); });
}

export async function suite(name, options, tests) {
  const app = new App(options);
  const out = join(root, "target", "shots");
  mkdirSync(out, { recursive: true });
  let bad = 0;
  try {
    await app.start();
    for (const [title, f] of Object.entries(tests)) {
      const t = Date.now();
      try { await f(app); console.log(`ok   ${name}: ${title} (${Date.now() - t} ms)`); }
      catch (e) {
        bad++;
        console.log(`FAIL ${name}: ${title}\n     ${e.message}`);
        await app.shot(join(out, `fail-${name}-${bad}.png`)).catch(() => {});
      }
    }
  } catch (e) { bad++; console.log(`FAIL ${name}: could not start: ${e.message}`); }
  finally { await app.stop(); }
  process.exitCode = bad ? 1 : 0;
}
export const assert = (c, m) => { if (!c) throw new Error(m); };
export const shots = join(root, "target", "shots");
