# A server fn answers 20,000 maps, each in the list of the one above (40,000 levels). Then a
# second, small call: answered if the server is still there.
port=$((19700 + $$ % 90 + 1))
dir=$(mktemp -d)
"$QUILLO" run main.qwe --port $port > "$dir/log.txt" 2>&1 &
pid=$!
sleep 1.5
call() {
    curl -s -m 30 -o /dev/null -w '%{http_code}' -X POST -H 'content-type: application/json' \
        -H 'sec-fetch-site: same-origin' -d "[$1]" http://127.0.0.1:$port/_quillo/rpc/nested
}
echo "deep call: $(call 20000)"
sleep 0.5
echo "second call: $(call 1)"
kill $pid 2>/dev/null
wait $pid 2>/dev/null
echo "server's exit: $?"
rm -rf "$dir"
