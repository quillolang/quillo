# TLS 1.2 taken, no option to refuse it, and what a page and the log know of the handshake.
T=$(mktemp -d /tmp/q1872.XXXXXX)
QP=""
stop() { [ -n "$QP" ] && kill "$QP" 2>/dev/null && wait "$QP" 2>/dev/null; rm -rf "$T"; }
trap stop EXIT
P=$(node -e 'const s=require("net").createServer().listen(0,"127.0.0.1",()=>{console.log(s.address().port);s.close()})')
openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:P-256 -nodes -keyout "$T/k.pem" -out "$T/c.pem" -days 2 -subj /CN=localhost >/dev/null 2>&1
"$QUILLO" run main.qwe --port "$P" --https --no-http3 --tls-cert "$T/c.pem" --tls-key "$T/k.pem" >"$T/log" 2>&1 &
QP=$!
i=0; while [ $i -lt 100 ]; do nc -z 127.0.0.1 "$P" 2>/dev/null && break; i=$((i+1)); sleep 0.1; done
out=$(echo | openssl s_client -connect 127.0.0.1:"$P" -servername localhost -tls1_2 -cipher ECDHE-ECDSA-AES128-GCM-SHA256 2>&1)
case "$out" in *"Cipher is ECDHE"*) echo "TLS 1.2: accepted" ;; *) echo "TLS 1.2: refused" ;; esac
echo "options of \`quillo run\` that name a TLS version or group: $("$QUILLO" run --help 2>&1 | grep -c -i -E -e '--tls-(min|version|groups|kx)|--pq|--post-quantum')"
echo "the page: $(curl -sk "https://127.0.0.1:$P/")"
echo "log lines that name a TLS version or group: $(grep -c -i -E 'TLS ?1\.[23]|X25519|MLKEM' "$T/log")"
