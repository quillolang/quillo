#!/bin/sh
# Reads App.swift: whether the wire's handler takes a message from app.toml's `site`.
here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../../.." && pwd)
s="$root/mobile/ios/Quillo/App.swift"
wire=$(sed -n '/^final class Wire/,/^}/p' "$s" | grep "frameInfo.isMainFrame")
owns=$(sed -n '/^func programOwns/,/^}/p' "$s")
if echo "$wire" | grep -q programOwns && echo "$owns" | grep -q ownSite; then
    echo "ios wire takes the site's pages: yes"
else
    echo "ios wire takes the site's pages: no"
fi
k="$root/mobile/android/app/src/main/java/org/quillolang/app/Bridge.kt"
grep -q 'val program = setOf(MainActivity.ORIGIN)' "$k" && echo "android wire: the program's origin only"
