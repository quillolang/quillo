# Start with a secret of 32 hex characters, 16 random bytes, and print what the start said.
T=$(mktemp -d /tmp/q1877.XXXXXX)
QP=""
stop() { [ -n "$QP" ] && kill "$QP" 2>/dev/null && wait "$QP" 2>/dev/null; rm -rf "$T"; }
trap stop EXIT
P=$(node -e 'const s=require("net").createServer().listen(0,"127.0.0.1",()=>{console.log(s.address().port);s.close()})')
QUILLO_SECRET=$(openssl rand -hex 16) "$QUILLO" run main.qwe --port "$P" >"$T/log" 2>&1 &
QP=$!
i=0; while [ $i -lt 100 ]; do nc -z 127.0.0.1 "$P" 2>/dev/null && break; i=$((i+1)); sleep 0.1; done
curl -s -o /dev/null "http://127.0.0.1:$P/"
echo "the start's log, for a secret of 32 hex characters (128 bits):"
sed "s/:$P/:PORT/" "$T/log"
