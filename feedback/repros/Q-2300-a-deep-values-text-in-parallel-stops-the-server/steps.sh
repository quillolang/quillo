# One request writes a list of 9,000 levels as text in two functions of `parallel`. Then a second,
# small request: answered if the server is still there.
port=$(node -e 'const s=require("net").createServer().listen(0,"127.0.0.1",()=>{console.log(s.address().port);s.close()})')
dir=$(mktemp -d)
"$QUILLO" run main.qwe --port "$port" > "$dir/log.txt" 2>&1 &
pid=$!
i=0; while [ $i -lt 100 ]; do nc -z 127.0.0.1 "$port" 2>/dev/null && break; i=$((i+1)); sleep 0.1; done
echo "deep request: $(curl -s -m 30 -w ' %{http_code}' "http://127.0.0.1:$port/deep")"
sleep 0.5
echo "second request: $(curl -s -m 30 -w ' %{http_code}' "http://127.0.0.1:$port/ping")"
kill $pid 2>/dev/null
wait $pid 2>/dev/null
echo "server's exit: $?"
rm -rf "$dir"
