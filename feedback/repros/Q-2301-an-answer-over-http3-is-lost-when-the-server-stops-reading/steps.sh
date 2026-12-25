#!/bin/sh
# A server that takes bodies of 1 MB, and a post of 3 MB to it, over HTTP/2 and over HTTP/3.
here=$(cd "$(dirname "$0")" && pwd)
t=$(mktemp -d) && trap 'rm -rf "$t"' EXIT
cp "$here/main.qwe" "$t/" && cd "$t" || exit 1
openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:P-256 -nodes -keyout k.pem -out c.pem -days 2 -subj /CN=localhost -addext subjectAltName=DNS:localhost -addext basicConstraints=critical,CA:FALSE >/dev/null 2>&1
"$QUILLO" run main.qwe --port 0 --https --no-wt --max-body 1MB --tls-cert c.pem --tls-key k.pem >run.log 2>&1 &
pid=$!
n=0
until grep -q "listening on" run.log || [ $n -ge 300 ] || ! kill -0 $pid 2>/dev/null; do n=$((n + 1)); sleep 0.1; done
port=$(sed -n 's/.*listening on https:\/\/[^ ]*:\([0-9][0-9]*\).*/\1/p' run.log | head -1)
[ -n "$port" ] || { cat run.log; echo "not started"; exit 1; }
for v in 2 3; do
    cat > call.qwe <<Q
let r = http.post("https://localhost:$port/up", "x" | repeat(3000000), null, { ca: "c.pem", http: "$v", public_only: false })
print(r.status)
Q
    said=$("$QUILLO" run call.qwe 2>&1)
    case "$said" in *"Remote reset"*) said="Remote reset" ;; esac
    echo "over HTTP/$v: $said"
done
kill $pid 2>/dev/null
wait $pid 2>/dev/null
