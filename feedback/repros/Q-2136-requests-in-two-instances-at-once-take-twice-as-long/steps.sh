# One request alone, then two at once (a connection each, so an instance each): the best of five.
p=$((18700 + $$ % 90 + 6))
"$QUILLO" run main.qwe --port $p --instances 2 > log.txt 2>&1 &
pid=$!
for i in $(seq 500); do curl -s -o /dev/null --max-time 2 127.0.0.1:$p/work && break; sleep 0.02; done
python3 - $p <<'PY'
import sys, time, threading, urllib.request
port = sys.argv[1]
def get(out=None):
    t = time.time()
    urllib.request.urlopen("http://127.0.0.1:%s/work" % port, timeout=60).read()
    if out is not None: out.append(time.time() - t)
    return time.time() - t
for i in range(4): get()
alone = min(get() for i in range(5))
both = []
for r in range(5):
    got = []
    ts = [threading.Thread(target=get, args=(got,)) for i in range(2)]
    [t.start() for t in ts]; [t.join() for t in ts]
    both.append(max(got))
both = min(both)
print("two instances busy at once: each request takes %s (%d ms alone, %d ms at once)" % ("much longer than alone" if both >= alone * 1.5 else "about as long as alone", alone * 1000, both * 1000))
PY
kill $pid; wait $pid 2>/dev/null
rm -f log.txt
