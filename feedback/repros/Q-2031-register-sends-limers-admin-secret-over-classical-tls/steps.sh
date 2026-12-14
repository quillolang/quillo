# An openssl server in limer's place, and the groups the registration's ClientHello offers.
T=$(mktemp -d /tmp/q2031.XXXXXX)
QP=""; SP=""
stop() { [ -n "$QP" ] && kill "$QP" 2>/dev/null && wait "$QP" 2>/dev/null; [ -n "$SP" ] && kill "$SP" 2>/dev/null && wait "$SP" 2>/dev/null; rm -rf "$T" tmp; }
trap stop EXIT
port() { node -e 'const s=require("net").createServer().listen(0,"127.0.0.1",()=>{console.log(s.address().port);s.close()})'; }
up() { i=0; while [ $i -lt 100 ]; do nc -z 127.0.0.1 "$1" 2>/dev/null && break; i=$((i+1)); sleep 0.1; done; }
cert() { openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:P-256 -nodes -keyout "$T/k.pem" -out "$T/c.pem" -days 2 -subj /CN=localhost >/dev/null 2>&1; }

cert; A=$(port)
openssl s_server -accept "$A" -cert "$T/c.pem" -key "$T/k.pem" -www -tls1_3 -trace >"$T/trace" 2>&1 &
SP=$!
up "$A"; P=$(port)
LIMER_ADMIN_SECRET=$(openssl rand -hex 32) "$QUILLO" run main.qwe --port "$P" --register "https://localhost:$A" >"$T/log" 2>&1 &
QP=$!
up "$P"; sleep 2
echo "groups --register offered: $(awk '/extension_type=supported_groups/{on=1;next} on&&/extension_type=/{exit} on{print $1}' "$T/trace" | tr '\n' ' ')"
