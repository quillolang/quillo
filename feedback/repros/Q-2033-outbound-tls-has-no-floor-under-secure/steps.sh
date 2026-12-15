# An openssl server that speaks TLS 1.2 alone, with a CA and a leaf, and one http.get to it under --secure.
T=$(mktemp -d /tmp/q2033.XXXXXX)
QP=""; SP=""
stop() { [ -n "$QP" ] && kill "$QP" 2>/dev/null && wait "$QP" 2>/dev/null; [ -n "$SP" ] && kill "$SP" 2>/dev/null && wait "$SP" 2>/dev/null; rm -rf "$T" tmp; }
trap stop EXIT
port() { node -e 'const s=require("net").createServer().listen(0,"127.0.0.1",()=>{console.log(s.address().port);s.close()})'; }
up() { i=0; while [ $i -lt 100 ]; do nc -z 127.0.0.1 "$1" 2>/dev/null && break; i=$((i+1)); sleep 0.1; done; }
cert() { openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:P-256 -nodes -keyout "$T/k.pem" -out "$T/c.pem" -days 2 -subj /CN=localhost >/dev/null 2>&1; }

mkdir -p tmp; P=$(port)
openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:P-256 -nodes -keyout "$T/ca.key" -out tmp/ca.pem -days 2 -subj "/CN=q2033 ca" >/dev/null 2>&1
openssl req -newkey ec -pkeyopt ec_paramgen_curve:P-256 -nodes -keyout "$T/k.pem" -out "$T/req.pem" -subj /CN=localhost >/dev/null 2>&1
printf 'subjectAltName=DNS:localhost\nbasicConstraints=CA:FALSE\n' > "$T/ext"
openssl x509 -req -in "$T/req.pem" -CA tmp/ca.pem -CAkey "$T/ca.key" -CAcreateserial -days 2 -extfile "$T/ext" -out "$T/c.pem" >/dev/null 2>&1
openssl s_server -accept "$P" -cert "$T/c.pem" -key "$T/k.pem" -www -tls1_2 >/dev/null 2>&1 &
SP=$!
up "$P"
PORT=$P "$QUILLO" run main.qwe --secure 2>&1 | sed "s/:$P/:PORT/g" | cut -c1-240
