#!/usr/bin/env bash
# Install the built programs for this user, with a Start menu entry. A copy that is running cannot
# be overwritten but can be renamed, so it keeps going and the next start gets the new one.
cd "$(dirname "$0")/.." || exit 1
to="$(cygpath "$LOCALAPPDATA")/Programs/Manifold"
mkdir -p "$to" || exit 1
rm -f "$to"/*.old.exe 2>/dev/null
put() { # built name, installed name
  cp "target/release/$1.exe" "$to/$2.new.exe" || exit 1
  if [ -e "$to/$2.exe" ]; then mv -f "$to/$2.exe" "$to/$2.$$.old.exe" || exit 1; fi
  mv "$to/$2.new.exe" "$to/$2.exe" || exit 1
}
put manifold-app Manifold
put mfld mfld
rm -f "$to"/*.old.exe 2>/dev/null
powershell.exe -NoProfile -ExecutionPolicy RemoteSigned -File scripts/shortcut.ps1 -Exe "$(cygpath -w "$to/Manifold.exe")" || exit 1
ls -la "$to"
