# Starts the program (the first run builds the plugin, which can take a while), then asks:
# a small size, one no machine has, then a plain request.
port=$((18900 + $$ % 90 + 2))
if lsof -i :$port >/dev/null 2>&1; then echo "port $port is in use"; exit 1; fi
"$QUILLO" run main.qwe --port $port --log off > log.txt 2>&1 &
pid=$!
for i in $(seq 1 480); do
    grep -q "listening on" log.txt && break
    kill -0 $pid 2>/dev/null || break
    perl -e 'select(undef, undef, undef, 0.25)'
done
for path in /zeros/1000 /zeros/1000000000000000 /alive; do
    echo "GET $path -> $(curl -s --max-time 20 -w ' [%{http_code}]' 127.0.0.1:$port$path)"
done
kill $pid 2>/dev/null
wait $pid 2>/dev/null
echo "--- server log ---"
grep -v "^quillo: building" log.txt
rm -f log.txt
