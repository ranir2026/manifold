import { createServer } from "node:http";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { assert, shots, sleep, suite } from "./e2e.mjs";

const page = `<!doctype html><title>Test page</title><h1>Hello</h1>
<label for=n>Name</label><input id=n><input type=password aria-label=Secret value=hunter2>
<label><input type=checkbox id=c> Agree</label>
<select id=s aria-label=Color><option value=r>Red<option value=g>Green</select>
<button id=b onclick="out.textContent='hi '+n.value;console.log('clicked',{a:1})">Greet</button>
<p id=out></p><a href="/two">Second page</a> <a href="/two" target=_blank>New tab</a>
<div style="height:2000px"></div><button id=far onclick="document.title='far clicked'">Far away</button>
<button id=under style="position:absolute;left:300px;top:300px">Under</button><div id=cover style="position:absolute;left:280px;top:290px;width:200px;height:60px;background:#ccc"></div>
<script>n.addEventListener('keydown',e=>{if(e.key==='Enter')out.textContent='entered'});setTimeout(()=>document.body.append(Object.assign(document.createElement('i'),{id:'late',textContent:'late text'})),700)</script>`;
const server = createServer((q, r) => { r.setHeader("content-type", "text/html"); r.end(q.url === "/two" ? "<title>Two</title><h1>Page two</h1><script>throw new Error('boom')</script>" : page); });
await new Promise((r) => server.listen(0, "127.0.0.1", r));
const url = `http://127.0.0.1:${server.address().port}/`;
const b = (a, ...x) => a.cmux(["browser", ...x]).then((s) => s.trimEnd());
const fails = async (p, m) => { try { await p; } catch (e) { assert(e.message.includes(m), `wrong error: ${e.message}`); return; } throw new Error(`expected an error with "${m}"`); };
let ref;

await suite("browser", { profile: process.argv[2] ?? "debug",}, {
  "opens in a split and loads": async (a) => {
    await b(a, "open", url);
    await b(a, "wait", "--load", "--url-contains", "127.0.0.1");
    assert((await b(a, "get", "title")) === "Test page", "title");
    assert((await b(a, "url")) === url, "url");
    await a.until("tab title", () => a.js(`[...document.querySelectorAll(".tab .name")].some((x) => x.textContent === "Test page")`));
    assert((await a.js(`document.querySelector(".address").value`)) === url, "address bar");
  },
  "snapshot gives refs and hides passwords": async (a) => {
    const s = await b(a, "snapshot");
    assert(/heading "Hello" \[level=1\]/.test(s), s);
    assert(!s.includes("hunter2"), "password leaked into the snapshot");
    ref = /textbox "Name" \[ref=(@e\d+)\]/.exec(s)?.[1];
    assert(ref, `no ref for Name in:\n${s}`);
    const i = await b(a, "snapshot", "-i");
    assert(!i.includes("heading") && i.includes('button "Greet"'), i);
  },
  "fill, click, press, check, select": async (a) => {
    await b(a, "fill", ref, "Ada");
    await b(a, "click", "#b");
    assert((await b(a, "get", "text", "#out")) === "hi Ada", await b(a, "get", "text", "#out"));
    await b(a, "fill", ref, "Bob");
    assert((await b(a, "get", "value", ref)) === "Bob", "fill must replace");
    await b(a, "focus", ref);
    await b(a, "press", "Enter");
    assert((await b(a, "get", "text", "#out")) === "entered", "enter key");
    await b(a, "check", "#c");
    await b(a, "check", "#c");
    assert((await b(a, "is", "checked", "#c")) === "true", "check");
    await b(a, "uncheck", "#c");
    assert((await b(a, "is", "checked", "#c")) === "false", "uncheck");
    await b(a, "select", "#s", "Green");
    assert((await b(a, "get", "value", "#s")) === "g", "select");
  },
  "scrolls to far targets and refuses covered ones": async (a) => {
    await b(a, "click", "#far");
    assert((await b(a, "get", "title")) === "far clicked", "far click");
    await fails(b(a, "click", "#under"), "covered by div#cover");
    await fails(b(a, "click", "#nothing"), "nothing matches");
    await fails(b(a, "click", "@e999"), "stale");
  },
  "wait, eval and console": async (a) => {
    await b(a, "wait", "--text", "late text");
    await fails(b(a, "wait", "--selector", "#never", "--timeout", "300"), "still waiting");
    assert((await b(a, "eval", "1 + 1")) === "2", "eval");
    assert((await b(a, "eval", "Promise.resolve('p')")) === "p", "promise");
    await fails(b(a, "eval", "nope.x"), "ReferenceError");
    assert((await b(a, "console")).includes("clicked"), "console");
  },
  "screenshot has pixels": async (a) => {
    const f = join(shots, "browser-pane.png");
    await b(a, "screenshot", "--out", f);
    assert(readFileSync(f).length > 3000, "tiny screenshot");
  },
  "links, history, new tab and page errors": async (a) => {
    await b(a, "click", "a[href='/two']");
    await b(a, "wait", "--url-contains", "/two", "--load");
    await a.until("page error", async () => (await b(a, "errors")).includes("boom"));
    await b(a, "back");
    await b(a, "wait", "--selector", "#n", "--load");
    const tabs = () => a.js(`document.querySelectorAll(".tab").length`);
    const n = await tabs();
    await b(a, "click", "a[target]");
    await a.until("new tab", async () => (await tabs()) === n + 1);
  },
  "a page cannot reach the app": async (a) => {
    await fails(b(a, "goto", "http://tauri.localhost/index.html"), "cannot be opened");
    await b(a, "goto", url);
    await b(a, "wait", "--load", "--selector", "#n");
    const r = await b(a, "eval", `(async () => { try { return "GOT " + JSON.stringify(await window.__TAURI_INTERNALS__.invoke("rpc", { method: "system.ping", params: {} })); } catch (e) { return "denied: " + e; } })()`);
    assert(r.startsWith("denied"), `a web page called the backend: ${r}`);
    const f = await b(a, "eval", `fetch("http://ipc.localhost/rpc", { method: "POST", body: "{}" }).then((r) => "status " + r.status, (e) => "blocked")`);
    assert(/blocked|status 4|status 5/.test(f), f);
  },
  "works while its workspace is hidden": async (a) => {
    const id = (await a.rpc("browser.url.get")).surface_id;
    await a.cmux(["new-workspace", "--focus", "true"]);
    await sleep(300);
    await a.cmux(["browser", "--surface", id, "fill", "#n", "Hidden"]);
    await a.cmux(["browser", "--surface", id, "click", "#b"]);
    assert((await a.cmux(["browser", "--surface", id, "get", "text", "#out"])).trim() === "hi Hidden", "hidden click");
    await a.cmux(["browser", "--surface", id, "screenshot", "--out", join(shots, "hidden.png")]);
    await fails(b(a, "snapshot"), "no browser in this workspace");
    await a.cmux(["select-workspace", "workspace:1"]);
  },
  "closing the tab closes the page": async (a) => {
    const list = async () => (await (await fetch(`http://127.0.0.1:${a.port}/json`)).json()).length;
    const ids = (await a.rpc("surface.list")).surfaces.filter((s) => s.type === "browser");
    for (const s of ids) await a.cmux(["close-surface", "--surface", s.id]);
    await a.until("no browser surfaces", async () => !(await a.rpc("surface.list")).surfaces.some((s) => s.type === "browser"));
    await a.until("ui alive", () => a.js(`document.querySelectorAll(".browser").length === 0`));
    await list();
  },
});
server.close();
