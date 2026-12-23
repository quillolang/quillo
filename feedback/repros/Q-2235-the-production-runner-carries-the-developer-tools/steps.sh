#!/bin/sh
# Builds the program as one executable and looks in it for a method name only the language
# server has.
here=$(cd "$(dirname "$0")" && pwd)
t=$(mktemp -d) && trap 'rm -rf "$t"' EXIT
cp "$here/main.qwe" "$t/" && cd "$t" || exit 1
"$QUILLO" build main.qwe --binary -o app >build.log 2>&1 || { cat build.log; echo "not built"; exit 1; }
[ -s app ] || { cat build.log; echo "not built"; exit 1; }
if grep -aq "textDocument/publishDiagnostics" app; then
    echo "the deployed program carries the language server: yes"
else
    echo "the deployed program carries the language server: no"
fi
