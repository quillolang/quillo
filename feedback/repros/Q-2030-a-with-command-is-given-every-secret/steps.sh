# A server with two secrets in its environment, and a --with command that prints what it was given of them.
T=$(mktemp -d /tmp/q2030.XXXXXX)
QP=""; SP=""
stop() { [ -n "$QP" ] && kill "$QP" 2>/dev/null && wait "$QP" 2>/dev/null; [ -n "$SP" ] && kill "$SP" 2>/dev/null && wait "$SP" 2>/dev/null; rm -rf "$T" tmp; }
trap stop EXIT
port() { node -e 'const s=require("net").createServer().listen(0,"127.0.0.1",()=>{console.log(s.address().port);s.close()})'; }
up() { i=0; while [ $i -lt 100 ]; do nc -z 127.0.0.1 "$1" 2>/dev/null && break; i=$((i+1)); sleep 0.1; done; }
cert() { openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:P-256 -nodes -keyout "$T/k.pem" -out "$T/c.pem" -days 2 -subj /CN=localhost >/dev/null 2>&1; }

P=$(port)
QUILLO_SECRET=$(openssl rand -hex 32) QUILLO_SERVICE_SECRET=$(openssl rand -hex 32) "$QUILLO" run main.qwe --port "$P" --with 'env | grep -E "^QUILLO_(SERVICE_)?SECRET=" | cut -c1-28' >"$T/log" 2>&1 &
QP=$!
up "$P"; sleep 0.5
grep -F "[env]" "$T/log" | sed 's/=.*/=.../'
echo "secrets the command was given: $(grep -c -E '^\[env\] QUILLO_(SERVICE_)?SECRET=' "$T/log")"
