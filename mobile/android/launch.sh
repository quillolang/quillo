#!/bin/sh
# Starts a debug build that is installed on a connected phone or an emulator, with scripts that run
# in the program's pages, one for each page as it loads: for tests and screenshots.
#
#   mobile/android/launch.sh <app id> [script ...]         nine at most
#   mobile/android/launch.sh org.example.notes "location.href = '/new'" "document.title"
#
# The app takes them only with a token from its own files, good for one launch, which adb's `run-as`
# alone can write there: another app on the phone can start the activity, and cannot do that
# (FEEDBACK131.md, Q-2152, decided 2026-12-17; branch feedback131). ADB names another adb;
# ANDROID_SERIAL the device, as adb has it.
set -e
id=$1
[ -n "$id" ] || { echo "usage: launch.sh <app id> [script ...]" >&2; exit 2; }
printf '%s' "$id" | LC_ALL=C grep -Eq '^[A-Za-z][A-Za-z0-9_]*(\.[A-Za-z][A-Za-z0-9_]*)+$' || { echo "launch.sh: \"$id\" is not an app's id, like org.example.notes" >&2; exit 2; }
shift
[ $# -le 9 ] || { echo "launch.sh: nine scripts at most, not $#" >&2; exit 2; }
adb=${ADB:-${ANDROID_HOME:-$HOME/Library/Android/sdk}/platform-tools/adb}
token=$(LC_ALL=C tr -dc 'A-Za-z0-9' < /dev/urandom | head -c 32)
"$adb" shell am force-stop "$id"
printf '%s' "$token" | "$adb" shell "run-as $id sh -c 'mkdir -p files && umask 077 && cat > files/.quillo-eval'" ||
    { echo "launch.sh: $id is not a debug build on this device (a release build takes no scripts)" >&2; exit 1; }
n=0; extras="--es token $token"
for s in "$@"; do
    n=$((n + 1)); name=eval; [ $n -eq 1 ] || name=eval$n
    extras="$extras --es $name base64:$(printf '%s' "$s" | base64 | tr -d '\n')"
done
"$adb" shell "am start -n $id/org.quillolang.app.MainActivity $extras"
