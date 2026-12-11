# HTTP/1.1 against HTTP/2 under --max-connections 4, plain and TLS, and one h2c connection's bodies.
port=$((19400 + $$ % 90 + 1))
dir=$(mktemp -d)
"$QUILLO" run main.qwe --port $port --max-connections 4 --max-memory 64MB > "$dir/plain.txt" 2>&1 &
pid=$!
sleep 1.5
# h2c first, on a server with nothing open: an h2c connection is held to the limit as it is
# accepted (as HTTP/1.1), and let go of its place once its preface is read.
python3 h2.py both $port 20
sleep 2
start=$(ps -o rss= -p $pid | tr -d ' ')
python3 h2.py bodies $port 60 8 &
cpid=$!
peak=0
for i in $(seq 1 48); do
    r=$(ps -o rss= -p $pid | tr -d ' ')
    [ "${r:-0}" -gt "$peak" ] && peak=$r
    sleep 0.25
done
wait $cpid
echo "server RSS at start: $((start / 1024)) MB, peak while one h2c connection sends: $((peak / 1024)) MB (--max-memory 64MB)"
kill $pid
wait $pid 2>/dev/null
echo "log lines refusing a connection: $(grep -c 'closed as it comes' "$dir/plain.txt")"

openssl req -x509 -newkey rsa:2048 -nodes -keyout "$dir/k.pem" -out "$dir/c.pem" -days 2 -subj /CN=localhost >/dev/null 2>&1
tport=$((port + 100))
"$QUILLO" run main.qwe --port $tport --https --no-http3 --tls-cert "$dir/c.pem" --tls-key "$dir/k.pem" --max-connections 4 > "$dir/tls.txt" 2>&1 &
pid=$!
sleep 1.5
python3 h2.py tls $tport 20 http/1.1
sleep 1
python3 h2.py tls $tport 20 h2
kill $pid
wait $pid 2>/dev/null
rm -rf "$dir"
