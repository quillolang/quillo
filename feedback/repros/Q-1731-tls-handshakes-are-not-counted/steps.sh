# 2,000 silent TCP connections to an --https port with --max-connections 4: how many the server holds.
ulimit -n 8192 2>/dev/null || ulimit -n 4096 2>/dev/null
port=$((19500 + $$ % 90 + 1))
dir=$(mktemp -d)
openssl req -x509 -newkey rsa:2048 -nodes -keyout "$dir/k.pem" -out "$dir/c.pem" -days 2 -subj /CN=localhost >/dev/null 2>&1
"$QUILLO" run main.qwe --port $port --https --no-http3 --tls-cert "$dir/c.pem" --tls-key "$dir/k.pem" --max-connections 4 > "$dir/log.txt" 2>&1 &
pid=$!
sleep 1.5
python3 -c "
import socket, time, sys
s = []
for i in range(2000):
    try: s.append(socket.create_connection(('127.0.0.1', $port), timeout=2))
    except Exception: pass
time.sleep(4)
" &
cpid=$!
sleep 3
held=$(lsof -a -p $pid -iTCP:$port -sTCP:ESTABLISHED 2>/dev/null | tail -n +2 | wc -l | tr -d ' ')
echo "silent connections held by the server: $held of 2000 (--max-connections 4)"
wait $cpid
kill $pid
wait $pid 2>/dev/null
echo "log lines refusing a connection: $(grep -c 'closed as it comes' "$dir/log.txt")"
rm -rf "$dir"
