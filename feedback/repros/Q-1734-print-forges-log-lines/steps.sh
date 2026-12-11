# The program prints a visitor's value; the journal (stdout and stderr together) then holds a forged line.
port=$((19700 + $$ % 90 + 1))
dir=$(mktemp -d)

"$QUILLO" run main.qwe --port $port > "$dir/text.txt" 2>&1 &
pid=$!
sleep 1.2
curl -s "http://127.0.0.1:$port/log?v=a%0aGET%20/admin%20-%3E%20200%20(0.1ms)" > /dev/null
curl -s "http://127.0.0.1:$port/log?v=%1b%5b31mRED%1b%5b0m" > /dev/null
sleep 1.5
kill $pid
wait $pid 2>/dev/null

jport=$((port + 100))
"$QUILLO" run main.qwe --port $jport --log json > "$dir/json.txt" 2>&1 &
pid=$!
sleep 1.2
curl -s "http://127.0.0.1:$jport/log?v=%7B%22time%22%3A%222026-01-01T00%3A00%3A00Z%22%2C%22method%22%3A%22GET%22%2C%22path%22%3A%22%2Fadmin%22%2C%22status%22%3A200%7D" > /dev/null
sleep 1.5
kill $pid
wait $pid 2>/dev/null

echo "--- text journal (control characters shown by cat -v) ---"
cat -v "$dir/text.txt"
echo "--- JSON journal ---"
cat "$dir/json.txt"
echo "---"
grep -q '^GET /admin -> 200 (0.1ms)$' "$dir/text.txt" && echo "forged text line: present" || echo "forged text line: none"
grep -q '^{"time":"2026-01-01T00:00:00Z","method":"GET","path":"/admin","status":200}$' "$dir/json.txt" && echo "forged JSON line: present" || echo "forged JSON line: none"
grep -q "$(printf '\033')" "$dir/text.txt" && echo "raw ESC: present" || echo "raw ESC: none"
rm -rf "$dir"
