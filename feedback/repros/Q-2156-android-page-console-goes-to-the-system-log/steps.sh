#!/bin/sh
here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../../.." && pwd)
k="$root/mobile/android/app/src/main/java/org/quillolang/app/MainActivity.kt"
body=$(sed -n '/override fun onConsoleMessage/,/^            }/p' "$k")
if echo "$body" | grep -q "Log.i" && ! echo "$body" | grep -q debuggable; then echo "console to logcat in release builds: yes"; else echo "console to logcat in release builds: no"; fi
