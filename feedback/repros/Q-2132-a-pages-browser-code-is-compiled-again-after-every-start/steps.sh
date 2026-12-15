# Start, visit the page twice, stop; build, as a deploy does; start again and visit once.
# `quillo build` keeps the bundle of each page it can render (FEEDBACK130.md, Q-2132; branch
# feedback123-130), so the visit after the restart compiles nothing.
python3 -I -c '
n = 2000
out = []
for i in range(n):
    out.append("component C%d(start: int) {\n    state n = start\n    <button @click={() => { n = n + 1 }}>C%d: {n}</button>\n}\n" % (i, i))
out.append("component Page() {\n    <main>\n" + "\n".join("        <C%d start={%d}/>" % (i, i) for i in range(n)) + "\n    </main>\n}\n")
out.append("route GET / = <Page/>\nroute GET /plain = { ok: true }\n")
open("gen.qwe", "w").write("\n".join(out))
'
port=$((18600 + $$ % 90 + 2))
visit() { curl -s -o /dev/null --max-time 30 -w '%{time_total}' 127.0.0.1:$port/ | awk '{ printf "%d", $1 * 1000 }'; }
up() {
    "$QUILLO" run gen.qwe --port $port > log.txt 2>&1 &
    pid=$!
    for i in $(seq 1500); do curl -s -o /dev/null --max-time 1 127.0.0.1:$port/plain && break; sleep 0.02; done
}
up; first=$(visit); warm=$(visit); kill $pid; wait $pid 2>/dev/null
"$QUILLO" build gen.qwe > build.txt 2>&1 || cat build.txt
up; again=$(visit); kill $pid; wait $pid 2>/dev/null
rm -rf log.txt build.txt gen.qwe .quillo
[ "$warm" -lt 1 ] && warm=1
if [ "$again" -ge $((warm * 4)) ]; then echo "first visit after a restart: slow again (${first} ms first, ${warm} ms warm, ${again} ms after the restart)"; else echo "first visit after a restart: as fast as warm (${first} ms first, ${warm} ms warm, ${again} ms after the restart)"; fi
