#!/usr/bin/env bash
# Copy the two programs to app/, away from build cleanups. A copy that is running cannot be
# overwritten but can be renamed, so it keeps going and the next start gets the new one.
cd "$(dirname "$0")/.." && mkdir -p app || exit 1
rm -f app/*.old.exe 2>/dev/null
for f in cmux-app cmux; do
  cp "target/release/$f.exe" "app/$f.new.exe" || exit 1
  if [ -e "app/$f.exe" ]; then mv -f "app/$f.exe" "app/$f.$$.old.exe" || exit 1; fi
  mv "app/$f.new.exe" "app/$f.exe" || exit 1
done
rm -f app/*.old.exe 2>/dev/null
ls -la app
