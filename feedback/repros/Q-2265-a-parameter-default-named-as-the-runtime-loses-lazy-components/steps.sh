#!/bin/sh
# Starts the program as in production, and asks for each script the page names, and each those name.
here=$(cd "$(dirname "$0")" && pwd)
t=$(mktemp -d) && trap 'rm -rf "$t"' EXIT
cp "$here/main.qwe" "$t/" && cd "$t" || exit 1
"$QUILLO" run main.qwe --port 0 >run.log 2>&1 &
pid=$!
n=0
until grep -q "listening on" run.log || [ $n -ge 300 ] || ! kill -0 $pid 2>/dev/null; do n=$((n + 1)); sleep 0.1; done
at=$(sed -n 's/.*listening on \(http:[^ ]*\).*/\1/p' run.log | head -1)
[ -n "$at" ] || { cat run.log; kill $pid 2>/dev/null; echo "not started"; exit 1; }
bad=0
asked=0
for u in $(curl -s "$at/" | grep -oE '/_quillo/[br]/[0-9a-f]+\.js' | sort -u); do
    code=$(curl -s -o script.js -w '%{http_code}' "$at$u"); asked=$((asked + 1))
    [ "$code" = 200 ] || { echo "a page's file answers: $code"; bad=1; }
    for c in $(grep -oE '/_quillo/c/[0-9a-f]+\.js' script.js | sort -u); do
        code=$(curl -s -o /dev/null -w '%{http_code}' "$at$c"); asked=$((asked + 1))
        [ "$code" = 200 ] || { echo "a lazy component's file answers: $code"; bad=1; }
    done
done
kill $pid 2>/dev/null
wait $pid 2>/dev/null
[ $asked -gt 0 ] || { echo "the page names no script"; exit 1; }
[ $bad = 1 ] || echo "every file the page names answers 200"
