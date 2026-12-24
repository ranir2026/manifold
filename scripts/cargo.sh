#!/usr/bin/env bash
# Run cargo; when Smart App Control blocks a freshly linked build script or test, relink that one
# package and try again. Gives up after a few rounds. Never touches the security setting.
# Usage: scripts/cargo.sh build --workspace
cd "$(dirname "$0")/.." || exit 1
log=$(mktemp)
for round in 1 2 3 4 5 6; do
  cargo "$@" 2>&1 | tee "$log"
  code=${PIPESTATUS[0]}
  [ "$code" = 0 ] && break
  grep -q "os error 4551" "$log" || break
  blocked=$(grep -oE "(custom build command for|could not execute process) .[^\`]*" "$log" | grep -oE "build command for .*" | sed -E 's/.*for .//; s/ .*//' | sort -u)
  echo ">> Smart App Control blocked: ${blocked:-a test or program}; relinking (round $round)"
  if [ -n "$blocked" ]; then for p in $blocked; do cargo clean -p "$p" 2>/dev/null; done
  else touch crates/*/src/*.rs crates/core/tests/*.rs src-tauri/src/*.rs; fi
done
# A build can succeed and still leave a program Windows refuses to start.
if [ "$code" = 0 ] && [ "$1" = build ]; then
  dir=debug; case " $* " in *" --release "*) dir=release;; esac
  code=1
  node scripts/scrub.mjs "$dir"
  for round in 1 2 3 4 5 6; do
    bad=
    "target/$dir/mfld.exe" version >/dev/null 2>&1 || { bad="mfld.exe"; touch crates/cli/src/main.rs; }
    "target/$dir/manifold-app.exe" --version >/dev/null 2>&1 || { bad="$bad manifold-app.exe"; touch src-tauri/src/main.rs; }
    [ -z "$bad" ] && { code=0; echo "Both programs start."; break; }
    echo ">> blocked: $bad; relinking (round $round)"
    cargo "$@" 2>&1 | tail -1
    node scripts/scrub.mjs "$dir"
  done
fi
rm -f "$log"
exit "$code"
