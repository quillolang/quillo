# An --https server, and three handshakes: the hybrid group alone, the hybrid with X25519, and (HTTP/3) the hybrid alone.
openssl list -tls-groups 2>/dev/null | grep -q X25519MLKEM768 || { echo "this openssl has no X25519MLKEM768 (3.5 or newer is needed)"; exit 0; }
T=$(mktemp -d /tmp/q1870.XXXXXX)
QP=""
stop() { [ -n "$QP" ] && kill "$QP" 2>/dev/null && wait "$QP" 2>/dev/null; rm -rf "$T"; }
trap stop EXIT
P=$(node -e 'const s=require("net").createServer().listen(0,"127.0.0.1",()=>{console.log(s.address().port);s.close()})')
openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:P-256 -nodes -keyout "$T/k.pem" -out "$T/c.pem" -days 2 -subj /CN=localhost >/dev/null 2>&1
"$QUILLO" run main.qwe --port "$P" --https --tls-cert "$T/c.pem" --tls-key "$T/k.pem" >"$T/log" 2>&1 &
QP=$!
i=0; while [ $i -lt 100 ]; do nc -z 127.0.0.1 "$P" 2>/dev/null && break; i=$((i+1)); sleep 0.1; done
# The group a handshake settled on, or "refused".
shake() {
    out=$(echo | openssl s_client -connect 127.0.0.1:"$P" -servername localhost "$@" 2>&1)
    case "$out" in
        *"Cipher is TLS_"*) echo "$out" | sed -n -e 's/^Negotiated TLS1.3 group: //p' -e 's/^Peer Temp Key: \([A-Za-z0-9]*\).*/\1/p' | head -1 ;;
        *) echo refused ;;
    esac
}
echo "post-quantum only, TCP: $(shake -tls1_3 -groups X25519MLKEM768)"
echo "post-quantum first, then X25519, TCP: $(shake -tls1_3 -groups X25519MLKEM768:X25519)"
echo "post-quantum only, HTTP/3: $(shake -quic -alpn h3 -groups X25519MLKEM768)"
