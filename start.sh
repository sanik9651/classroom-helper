#!/usr/bin/env bash
set -e
cd /home/sanik/classroom-helper

# If already running on port 8080, just open the browser
if ss -tln 2>/dev/null | grep -q ':8080 '; then
  xdg-open "http://127.0.0.1:8080" >/dev/null 2>&1 || true
  exit 0
fi

exec ./target/release/classroom-helper
