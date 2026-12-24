#!/usr/bin/env bash
# Copy the two programs to app/, away from build cleanups.
cd "$(dirname "$0")/.." && mkdir -p app && cp target/release/cmux-app.exe target/release/cmux.exe app/ && ls -la app
