# The page bundles three instances name, then each name asked 30 times, a connection each.
p=$((18700 + $$ % 90 + 4))
"$QUILLO" run main.qwe --port $p --instances 3 > log.txt 2>&1 &
pid=$!
for i in $(seq 500); do curl -s -o /dev/null --max-time 1 127.0.0.1:$p/_quillo/health && break; sleep 0.02; done
names=$(for i in $(seq 30); do curl -s --max-time 2 127.0.0.1:$p/; echo; done | grep -o '/_quillo/b/[0-9a-f]*\.js' | sort -u)
whole=0; all=0
for n in $names; do
    for i in $(seq 30); do
        all=$((all + 1))
        curl -s -D - -o /dev/null --max-time 2 127.0.0.1:$p$n | grep -qi '^cache-control:.*immutable' || whole=$((whole + 1))
    done
done
kill $pid; wait $pid 2>/dev/null
rm -f log.txt
if [ "$all" -eq 0 ]; then echo "no page bundle was named"; elif [ "$whole" -gt 0 ]; then echo "a page's bundle asked of another instance: the whole program's, uncached ($whole of $all answers)"; else echo "a page's bundle asked of any instance: the page's, kept ($all answers)"; fi
