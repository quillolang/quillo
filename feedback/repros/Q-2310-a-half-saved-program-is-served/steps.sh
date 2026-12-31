#!/bin/sh
# Empties the program's file under a server, as a copy does first, and asks for its page.
here=$(cd "$(dirname "$0")" && pwd)
t=$(mktemp -d) && trap 'rm -rf "$t"' EXIT
cp "$here/main.qwe" "$t/" && cd "$t" || exit 1
"$QUILLO" run main.qwe --port 0 --reload >run.log 2>&1 &
pid=$!
n=0
until grep -q "listening on" run.log || [ $n -ge 300 ] || ! kill -0 $pid 2>/dev/null; do n=$((n + 1)); sleep 0.1; done
port=$(sed -n 's/.*listening on http:\/\/[^ ]*:\([0-9][0-9]*\).*/\1/p' run.log | head -1)
[ -n "$port" ] || { cat run.log; echo "not started"; exit 1; }
: >main.qwe
# Until the server has seen it: loaded as it is, or refused.
n=0
until grep -qE "quillo: (reloaded|still serving)" run.log || [ $n -ge 300 ]; do n=$((n + 1)); sleep 0.1; done
echo "while the file is empty: $(curl -s "http://127.0.0.1:$port/")"
kill $pid 2>/dev/null
wait $pid 2>/dev/null
