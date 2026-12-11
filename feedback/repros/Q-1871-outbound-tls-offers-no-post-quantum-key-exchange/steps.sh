# An openssl server that takes the hybrid group alone, with a CA and a leaf certificate, and one http.get to it.
openssl list -tls-groups 2>/dev/null | grep -q X25519MLKEM768 || { echo "this openssl has no X25519MLKEM768 (3.5 or newer is needed)"; exit 0; }
# The CA is read by the program, so it is kept in the repro's folder while the script runs.
T=tmp; rm -rf "$T"; mkdir "$T"
SP=""
stop() { [ -n "$SP" ] && kill "$SP" 2>/dev/null && wait "$SP" 2>/dev/null; rm -rf "$T"; }
trap stop EXIT
P=$(node -e 'const s=require("net").createServer().listen(0,"127.0.0.1",()=>{console.log(s.address().port);s.close()})')
openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:P-256 -nodes -keyout "$T/ca.key" -out "$T/ca.pem" -days 2 -subj "/CN=q1871 ca" >/dev/null 2>&1
openssl req -newkey ec -pkeyopt ec_paramgen_curve:P-256 -nodes -keyout "$T/k.pem" -out "$T/req.pem" -subj /CN=localhost >/dev/null 2>&1
printf 'subjectAltName=DNS:localhost\nbasicConstraints=CA:FALSE\n' > "$T/ext"
openssl x509 -req -in "$T/req.pem" -CA "$T/ca.pem" -CAkey "$T/ca.key" -CAcreateserial -days 2 -extfile "$T/ext" -out "$T/c.pem" >/dev/null 2>&1
openssl s_server -accept "$P" -cert "$T/c.pem" -key "$T/k.pem" -www -tls1_3 -groups X25519MLKEM768 -trace >"$T/trace" 2>&1 &
SP=$!
i=0; while [ $i -lt 100 ]; do nc -z 127.0.0.1 "$P" 2>/dev/null && break; i=$((i+1)); sleep 0.1; done
PORT=$P "$QUILLO" run main.qwe 2>&1 | sed "s/:$P/:PORT/g" | cut -c1-260
echo "groups the ClientHello offered:"
awk '/extension_type=supported_groups/{on=1;next} on&&/extension_type=/{exit} on{print}' "$T/trace" | sort -u
