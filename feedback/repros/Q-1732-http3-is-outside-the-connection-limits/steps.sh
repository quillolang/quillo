# HTTP/3 against --max-connections 4, and one connection's bodies against the server's memory.
client=../../../target/repro-h3client/release/h3client
[ -x "$client" ] || sh build.sh || { echo "cannot build the HTTP/3 client (cargo, offline)"; exit 0; }
port=$((19300 + $$ % 90 + 1))
dir=$(mktemp -d)
openssl req -x509 -newkey rsa:2048 -nodes -keyout "$dir/k.pem" -out "$dir/c.pem" -days 2 -subj /CN=localhost >/dev/null 2>&1
"$QUILLO" run main.qwe --port $port --https --tls-cert "$dir/c.pem" --tls-key "$dir/k.pem" --max-connections 4 --max-memory 64MB > "$dir/log.txt" 2>&1 &
pid=$!
sleep 2
"$client" conns $port 20
start=$(ps -o rss= -p $pid | tr -d ' ')
"$client" bodies $port 60 8 &
cpid=$!
peak=0
for i in $(seq 1 40); do
    r=$(ps -o rss= -p $pid | tr -d ' ')
    [ "${r:-0}" -gt "$peak" ] && peak=$r
    sleep 0.25
done
echo "server RSS at start: $((start / 1024)) MB, peak while one HTTP/3 connection sends: $((peak / 1024)) MB (--max-memory 64MB)"
kill $cpid 2>/dev/null
kill $pid
wait $pid 2>/dev/null
grep -E 'HTTP/3|closed as it comes' "$dir/log.txt" | head -3
rm -rf "$dir"
