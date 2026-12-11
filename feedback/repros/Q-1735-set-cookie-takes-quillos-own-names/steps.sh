# Sign in, follow a link that names Quillo's session cookie, and ask who we are.
port=$((19800 + $$ % 90 + 1))
dir=$(mktemp -d)
"$QUILLO" run main.qwe --port $port > "$dir/log.txt" 2>&1 &
pid=$!
sleep 1.2
# The cookie is Secure (__Host-), so curl's jar would not send it over http: carried by hand.
cookie=$(curl -s -i -X POST http://127.0.0.1:$port/in | tr -d '\r' | sed -n 's/^set-cookie: \(__Host-quillo_session=[^;]*\);.*/\1/p')
echo "before: $(curl -s -H "cookie: $cookie" http://127.0.0.1:$port/who)"
answer=$(curl -s -i -H "cookie: $cookie" "http://127.0.0.1:$port/c2?n=__Host-quillo_session" | tr -d '\r')
echo "$answer" | grep -i '^HTTP/\|^set-cookie:'
new=$(echo "$answer" | sed -n 's/^set-cookie: \(__Host-quillo_session=[^;]*\);.*/\1/p')
[ -n "$new" ] && echo "after the link: $(curl -s -H "cookie: $new" http://127.0.0.1:$port/who)"
echo "refused: $(grep -c 'error:.*set_cookie' "$dir/log.txt")"
kill $pid
wait $pid 2>/dev/null
rm -rf "$dir"
