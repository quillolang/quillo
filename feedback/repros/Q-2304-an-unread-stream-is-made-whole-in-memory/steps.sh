#!/bin/sh
# A server that speaks HTTP/2 without TLS (h2c), and Node's client.
here=$(cd "$(dirname "$0")" && pwd)
t=$(mktemp -d) && trap 'rm -rf "$t"' EXIT
cp "$here/main.qwe" "$here/client.mjs" "$t/" && cd "$t" || exit 1
"$QUILLO" run main.qwe --port 0 --no-wt >run.log 2>&1 &
pid=$!
n=0
until grep -q "listening on" run.log || [ $n -ge 300 ] || ! kill -0 $pid 2>/dev/null; do n=$((n + 1)); sleep 0.1; done
port=$(sed -n 's/.*listening on http:\/\/[^ ]*:\([0-9][0-9]*\).*/\1/p' run.log | head -1)
[ -n "$port" ] || { cat run.log; echo "not started"; exit 1; }
node client.mjs "$port" "$pid"
kill $pid 2>/dev/null
wait $pid 2>/dev/null
