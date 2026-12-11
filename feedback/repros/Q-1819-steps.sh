# Peak memory of making the list, and of making it and failing on it.
dir=$(mktemp -d)
src=Q-1819-a-wrong-return-writes-the-whole-value-to-show-its-start.qwe
peak() {
    { cat "$src"; echo "print($1(3000000))"; } > "$dir/run.qwe"
    /usr/bin/time -l "$QUILLO" run "$dir/run.qwe" 2>&1 | awk '/peak memory footprint/{printf "%d", $1 / 1048576}'
}
a=$(peak made)
b=$(peak wrong)
echo "the list alone: $a MB; with the wrong return's message: $b MB; the message costs $((b - a)) MB more"
rm -rf "$dir"
