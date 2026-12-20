#!/bin/sh
# Builds one executable, starts it, and looks for the check's own warning in what the start says.
here=$(cd "$(dirname "$0")" && pwd)
t=$(mktemp -d) && trap 'rm -rf "$t"' EXIT
cp "$here/main.qwe" "$t/" && cd "$t" || exit 1
"$QUILLO" build main.qwe --binary -o app >build.log 2>&1 || { cat build.log; echo "not built"; exit 1; }
grep -q "unused variable" build.log || { cat build.log; echo "the build did not check"; exit 1; }
./app --port 0 >run.log 2>&1 &
pid=$!
n=0
until grep -q "listening on" run.log || [ $n -ge 300 ] || ! kill -0 $pid 2>/dev/null; do n=$((n + 1)); sleep 0.1; done
kill $pid 2>/dev/null
wait $pid 2>/dev/null
grep -q "listening on" run.log || { cat run.log; echo "not started"; exit 1; }
if grep -q "unused variable" run.log; then
    echo "the built program checked itself again at its start: yes"
else
    echo "the built program checked itself again at its start: no"
fi
