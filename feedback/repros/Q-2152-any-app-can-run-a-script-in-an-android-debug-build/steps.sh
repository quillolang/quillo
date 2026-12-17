#!/bin/sh
# Reads MainActivity for what a launch script needs besides a debuggable build.
here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../../.." && pwd)
k="$root/mobile/android/app/src/main/java/org/quillolang/app/MainActivity.kt"
if grep -q 'if (debuggable) intent?.extras' "$k"; then echo "launch scripts taken from any caller: yes"; else echo "launch scripts taken from any caller: no"; fi
grep -q 'android:exported="true"' "$root/mobile/android/app/src/main/AndroidManifest.xml" && echo "the activity is exported: yes"
