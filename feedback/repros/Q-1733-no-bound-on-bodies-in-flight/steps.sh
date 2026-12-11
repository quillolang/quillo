# 100 HTTP/1.1 uploads of 8 MiB at once, under --max-memory 64MB: the server's peak memory.
# --max-bodies 128MB (added with the fix, FEEDBACK110 Q-1733): the budget is the bound; its default,
# a quarter of the machine's memory, is more than these 800 MB on most machines. An older quillo
# without the option stops at it: give it QUILLO_OLD=1 to leave it out.
port=$((19600 + $$ % 90 + 1))
dir=$(mktemp -d)
head -c 8388608 /dev/zero > "$dir/body.bin"
"$QUILLO" run main.qwe --port $port --max-memory 64MB $([ -n "$QUILLO_OLD" ] || echo --max-bodies 128MB) > "$dir/log.txt" 2>&1 &
pid=$!
sleep 1.5
start=$(ps -o rss= -p $pid | tr -d ' ')
for i in $(seq 1 100); do
    curl -s -m 40 --data-binary @"$dir/body.bin" http://127.0.0.1:$port/slowpost -o /dev/null &
done
peak=0
for i in $(seq 1 40); do
    r=$(ps -o rss= -p $pid | tr -d ' ')
    [ "${r:-0}" -gt "$peak" ] && peak=$r
    sleep 0.25
done
echo "server RSS at start: $((start / 1024)) MB, peak while 100 uploads wait: $((peak / 1024)) MB (--max-memory 64MB)"
kill $pid
wait $pid 2>/dev/null
sleep 1
rm -rf "$dir"
