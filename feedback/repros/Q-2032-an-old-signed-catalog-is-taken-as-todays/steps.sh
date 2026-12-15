# A registry that serves today's signed catalog, then yesterday's, which is signed as well and
# holds the plugin before its fix. What `quillo install --force` leaves in the folder.
T=$(mktemp -d /tmp/q2032.XXXXXX)
NP=""
stop() { [ -n "$NP" ] && kill "$NP" 2>/dev/null && wait "$NP" 2>/dev/null; rm -rf "$T"; }
trap stop EXIT

echo today >"$T/which"
node registry.mjs "$T" &
NP=$!
i=0; while [ ! -s "$T/port" ] && [ $i -lt 100 ]; do i=$((i+1)); sleep 0.1; done
R="http://127.0.0.1:$(cat "$T/port")"
install() { HOME="$T" QUILLO_CATALOG_RECORD_DIR="$T/record" "$QUILLO" install --registry "$R" --registry-key "$(cat "$T/key")" --dir "$T/app" "$@" 2>&1 | sed "s|$R|REGISTRY|g; s|$T|T|g; s|signed on [0-9: -]* UTC|signed on DAY|g"; }
version() { sed -n 's|^//! version: ||p' "$T/app/hi.qwer"; }

install hi
echo "the plugin after today's catalog: $(version)"
echo yesterday >"$T/which"
install hi --force
echo "the plugin after yesterday's catalog: $(version)"
