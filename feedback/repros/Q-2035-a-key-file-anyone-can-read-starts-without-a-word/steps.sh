# A private key and an env file of mode 644, and what the start says of them.
T=$(mktemp -d /tmp/q2035.XXXXXX)
QP=""; SP=""
stop() { [ -n "$QP" ] && kill "$QP" 2>/dev/null && wait "$QP" 2>/dev/null; [ -n "$SP" ] && kill "$SP" 2>/dev/null && wait "$SP" 2>/dev/null; rm -rf "$T" tmp; }
trap stop EXIT
port() { node -e 'const s=require("net").createServer().listen(0,"127.0.0.1",()=>{console.log(s.address().port);s.close()})'; }
up() { i=0; while [ $i -lt 100 ]; do nc -z 127.0.0.1 "$1" 2>/dev/null && break; i=$((i+1)); sleep 0.1; done; }
cert() { openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:P-256 -nodes -keyout "$T/k.pem" -out "$T/c.pem" -days 2 -subj /CN=localhost >/dev/null 2>&1; }

cert; chmod 644 "$T/k.pem"; P=$(port)
printf 'QUILLO_SECRET=%s\n' "$(openssl rand -hex 32)" > "$T/env"; chmod 644 "$T/env"
"$QUILLO" run main.qwe --port "$P" --https --no-http3 --tls-cert "$T/c.pem" --tls-key "$T/k.pem" --env-file "$T/env" --secure >"$T/log" 2>&1 &
QP=$!
up "$P"; sleep 0.3
echo "the key's mode: $(ls -l "$T/k.pem" | cut -c1-10), the env file's: $(ls -l "$T/env" | cut -c1-10)"
echo "lines of the start that name the files' permissions: $(grep -c -i -E 'readable|permission|mode|chmod' "$T/log")"
sed "s/:$P/:PORT/" "$T/log" | cut -c1-200
