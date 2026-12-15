# The limits on core files a command started beside the server inherits, soft then hard.
p=$((18700 + $$ % 90 + 8))
rm -f limit.txt
"$QUILLO" run main.qwe --port $p --no-core-dumps --with "sh -c 'ulimit -c > limit.txt; ulimit -Hc >> limit.txt; sleep 20'" > log.txt 2>&1 &
pid=$!
for i in $(seq 150); do [ "$(wc -l < limit.txt 2>/dev/null | tr -d ' ')" = 2 ] && break; kill -0 $pid 2>/dev/null || break; sleep 0.02; done
kill $pid 2>/dev/null; wait $pid 2>/dev/null
if [ "$(tr '\n' ' ' < limit.txt 2>/dev/null)" = "0 0 " ]; then echo "--no-core-dumps: no core file, for what the server starts too (0 0)"; else echo "no option leaves no core file: $(head -1 log.txt)"; fi
rm -f log.txt limit.txt
