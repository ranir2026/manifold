// Rust writes source paths into programs, and those name the person who built them. Blank that
// name out, same length, so nothing else in the file moves.
import { readFileSync, writeFileSync } from "node:fs";
import { homedir } from "node:os";
import { basename, join } from "node:path";

const name = basename(homedir());
for (const f of ["manifold-app.exe", "mfld.exe"]) {
  const file = join(import.meta.dirname, "..", "target", process.argv[2] ?? "release", f);
  const b = readFileSync(file);
  let n = 0;
  for (const enc of ["latin1", "utf16le"]) for (const sep of ["\\", "/"]) {
    const find = Buffer.from(`Users${sep}${name}${sep}`, enc);
    const put = Buffer.from(`Users${sep}${"x".repeat(name.length)}${sep}`, enc);
    for (let i = b.indexOf(find); i >= 0; i = b.indexOf(find, i)) { put.copy(b, i); n++; }
  }
  if (n) writeFileSync(file, b);
  console.log(`${f}: ${n} paths cleaned`);
}
