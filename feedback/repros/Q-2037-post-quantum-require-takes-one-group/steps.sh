# --post-quantum require, and a handshake for each post-quantum group openssl has; then a
# policy that names ML-KEM-1024 alone.
T=$(mktemp -d /tmp/q2037.XXXXXX)
QP=""
stop() { [ -n "$QP" ] && kill "$QP" 2>/dev/null && wait "$QP" 2>/dev/null; rm -rf "$T" tmp; }
trap stop EXIT
port() { node -e 'const s=require("net").createServer().listen(0,"127.0.0.1",()=>{console.log(s.address().port);s.close()})'; }
up() { i=0; while [ $i -lt 100 ]; do nc -z 127.0.0.1 "$1" 2>/dev/null && break; i=$((i+1)); sleep 0.1; done; }
took() { out=$(echo | openssl s_client -connect 127.0.0.1:"$1" -servername localhost -tls1_3 -groups "$2" 2>&1); case "$out" in *"Cipher is TLS_"*) echo taken ;; *) echo refused ;; esac; }

openssl list -tls-groups 2>/dev/null | grep -q SecP384r1MLKEM1024 || { echo "this openssl has no SecP384r1MLKEM1024 (3.5 or newer is needed)"; exit 0; }
openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:P-256 -nodes -keyout "$T/k.pem" -out "$T/c.pem" -days 2 -subj /CN=localhost >/dev/null 2>&1
cp main.qwe "$T/main.qwe"
cd "$T" || exit 1
P=$(port)
"$QUILLO" run main.qwe --port "$P" --https --no-http3 --no-wt --tls-cert c.pem --tls-key k.pem --post-quantum require >log 2>&1 &
QP=$!
up "$P"
for g in X25519MLKEM768 SecP256r1MLKEM768 SecP384r1MLKEM1024 MLKEM1024; do
    echo "$g: $(took "$P" $g)"
done
kill "$QP" 2>/dev/null; wait "$QP" 2>/dev/null; QP=""

printf '[run]\ntls_groups = ["MLKEM1024"]\n' > quillo.policy
P=$(port)
"$QUILLO" run main.qwe --port "$P" --https --no-http3 --no-wt --tls-cert c.pem --tls-key k.pem >log 2>&1 &
QP=$!
up "$P"
echo "MLKEM1024 alone, by the policy: $(took "$P" MLKEM1024)"
echo "X25519MLKEM768 with that policy: $(took "$P" X25519MLKEM768)"
kill "$QP" 2>/dev/null; wait "$QP" 2>/dev/null; QP=""

printf '[run]\ntls_groups = ["SecP384r1MLKEM1024", "P-384"]\n' > quillo.policy
P=$(port)
"$QUILLO" run main.qwe --port "$P" --https --no-http3 --no-wt --tls-cert c.pem --tls-key k.pem >log 2>&1 &
QP=$!
up "$P"
echo "SecP384r1MLKEM1024, named by the policy: $(took "$P" SecP384r1MLKEM1024)"
echo "P-384, named by the policy: $(took "$P" P-384)"
echo "X25519 with that policy: $(took "$P" X25519)"
