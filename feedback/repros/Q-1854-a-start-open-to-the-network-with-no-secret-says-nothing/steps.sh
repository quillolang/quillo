# Start on every address with no secret, and print what the start said.
T=$(mktemp -d /tmp/q1854.XXXXXX)
QP=""
stop() { [ -n "$QP" ] && kill "$QP" 2>/dev/null && wait "$QP" 2>/dev/null; rm -rf "$T"; }
trap stop EXIT
P=$(node -e 'const s=require("net").createServer().listen(0,"0.0.0.0",()=>{console.log(s.address().port);s.close()})')
env -u QUILLO_SECRET "$QUILLO" run main.qwe --host 0.0.0.0 --port "$P" >"$T/log" 2>&1 &
QP=$!
i=0; while [ $i -lt 100 ]; do nc -z 127.0.0.1 "$P" 2>/dev/null && break; i=$((i+1)); sleep 0.1; done
curl -s -o /dev/null "http://127.0.0.1:$P/"
sed "s/:$P/:PORT/" "$T/log"
