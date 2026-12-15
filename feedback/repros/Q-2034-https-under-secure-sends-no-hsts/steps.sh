# The headers of a page from --https --secure.
T=$(mktemp -d /tmp/q2034.XXXXXX)
QP=""; SP=""
stop() { [ -n "$QP" ] && kill "$QP" 2>/dev/null && wait "$QP" 2>/dev/null; [ -n "$SP" ] && kill "$SP" 2>/dev/null && wait "$SP" 2>/dev/null; rm -rf "$T" tmp; }
trap stop EXIT
port() { node -e 'const s=require("net").createServer().listen(0,"127.0.0.1",()=>{console.log(s.address().port);s.close()})'; }
up() { i=0; while [ $i -lt 100 ]; do nc -z 127.0.0.1 "$1" 2>/dev/null && break; i=$((i+1)); sleep 0.1; done; }
cert() { openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:P-256 -nodes -keyout "$T/k.pem" -out "$T/c.pem" -days 2 -subj /CN=localhost >/dev/null 2>&1; }

cert; P=$(port)
QUILLO_SECRET=$(openssl rand -hex 32) "$QUILLO" run main.qwe --port "$P" --https --no-http3 --tls-cert "$T/c.pem" --tls-key "$T/k.pem" --secure >"$T/log" 2>&1 &
QP=$!
up "$P"
curl -skI "https://127.0.0.1:$P/" | tr -d '\r' | tr 'A-Z' 'a-z' | grep -v -E "^(date|x-request-id|content-length)"
