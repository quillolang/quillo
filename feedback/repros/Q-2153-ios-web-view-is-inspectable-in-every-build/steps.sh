#!/bin/sh
here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../../.." && pwd)
if grep -qE '^[[:space:]]*web\.isInspectable = true' "$root/mobile/ios/Quillo/App.swift"; then echo "inspectable in every build: yes"; else echo "inspectable in every build: no"; fi
