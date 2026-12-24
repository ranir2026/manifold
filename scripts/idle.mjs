// Start time, idle CPU and memory of the release build, and a capture of the real window.
import { execFileSync } from "node:child_process";
import { createServer } from "node:http";
import { join } from "node:path";
import { App, shots, sleep } from "./e2e.mjs";

const ps = (s) => execFileSync("powershell.exe", ["-NoProfile", "-Command", s], { encoding: "utf8" }).trim();
const web = createServer((_, r) => { r.setHeader("content-type", "text/html"); r.end(`<body style="margin:0;background:#fff;font:20px sans-serif;border:6px solid red;box-sizing:border-box;height:100vh">A web page inside the pane`); });
await new Promise((r) => web.listen(0, "127.0.0.1", r));
const t0 = Date.now();
const a = new App({ profile: process.argv[2] ?? "release", config: { terminal: { shell: "powershell" } } });
await a.start();
console.log(`start to usable: ${Date.now() - t0} ms`);
try {
  for (let i = 0; i < 5; i++) await a.mfld(["new-workspace"]);
  await sleep(5000);
  const q = `$all=Get-CimInstance Win32_Process; $ids=@(${a.proc.pid}); do { $n=$ids.Count; $ids=@($ids + ($all | ? { $ids -contains $_.ParentProcessId } | % ProcessId) | select -Unique) } while ($ids.Count -gt $n); $p=$ids | % { Get-Process -Id $_ -EA SilentlyContinue } | ? { $_.Name -in 'manifold-app','msedgewebview2' }; '{0} {1}' -f ($p | measure CPU -Sum).Sum, [int](($p | measure PrivateMemorySize64 -Sum).Sum/1MB)`;
  const m = () => ps(q).split(" ").map(Number);
  const x = m(), t = Date.now();
  await sleep(15000);
  const y = m();
  console.log(`idle, 6 terminals: ${(((y[0] - x[0]) / ((Date.now() - t) / 1000)) * 100).toFixed(2)}% of one core, ${y[1]} MB private`);

  await a.mfld(["browser", "open", `http://127.0.0.1:${web.address().port}/`]);
  await a.mfld(["browser", "wait", "--load", "--url-contains", "127.0.0.1"]);
  await sleep(1200);
  ps(`Add-Type -AssemblyName System.Drawing; Add-Type 'using System; using System.Runtime.InteropServices; public struct R { public int L,T,Rt,B; } public class W { [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr h, IntPtr d, uint f); [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out R r); [DllImport("user32.dll")] public static extern bool SetProcessDPIAware(); }'; [void][W]::SetProcessDPIAware(); $h=(Get-Process -Id ${a.proc.pid}).MainWindowHandle; $r=New-Object R; [void][W]::GetWindowRect($h,[ref]$r); $b=New-Object Drawing.Bitmap ($r.Rt-$r.L),($r.B-$r.T); $g=[Drawing.Graphics]::FromImage($b); $d=$g.GetHdc(); [void][W]::PrintWindow($h,$d,2); $g.ReleaseHdc($d); $b.Save('${join(shots, "window.png")}')`);
} finally { await a.stop(); web.close(); }
