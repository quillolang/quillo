# Milliseconds from start to the first answer, with two instances and with four.
took() {
    port=$1; shift
    t0=$(python3 -c 'import time; print(time.time())')
    "$QUILLO" run main.qwe --port $port "$@" > log.txt 2>&1 &
    pid=$!
    for i in $(seq 1500); do curl -s -o /dev/null --max-time 1 127.0.0.1:$port/ && break; sleep 0.02; done
    t1=$(python3 -c 'import time; print(time.time())')
    kill $pid; wait $pid 2>/dev/null
    python3 -c "print(int(($t1 - $t0) * 1000))"
}
p=$((18700 + $$ % 90 + 2))
# The quicker of two starts each: one slow start says nothing.
best() { a=$(took "$@"); b=$(took "$@"); if [ "$a" -lt "$b" ]; then echo $a; else echo $b; fi; }
two=$(best $p --instances 2)
four=$(best $((p + 1)) --instances 4)
rm -f log.txt
if [ $((four * 10)) -ge $((two * 13)) ]; then echo "four instances start: much slower than two (${two} ms, ${four} ms)"; else echo "four instances start: about as fast as two (${two} ms, ${four} ms)"; fi
