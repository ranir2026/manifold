#!/usr/bin/env bash
# Copy the two programs to app/, away from build cleanups. A copy that is running cannot be
# overwritten but can be renamed, so it keeps going and the next start gets the new one.
cd "$(dirname "$0")/.." && mkdir -p app || exit 1
rm -f app/*.old.exe 2>/dev/null
put() { # built name, installed name
  cp "target/release/$1.exe" "app/$2.new.exe" || exit 1
  if [ -e "app/$2.exe" ]; then mv -f "app/$2.exe" "app/$2.$$.old.exe" || exit 1; fi
  mv "app/$2.new.exe" "app/$2.exe" || exit 1
}
put cmux-app Manifold
put mfld mfld
# The names before 2026-12-24.
for f in cmux-app cmux; do [ -e "app/$f.exe" ] && mv -f "app/$f.exe" "app/$f.$$.old.exe"; done
rm -f app/*.old.exe 2>/dev/null
ls -la app
