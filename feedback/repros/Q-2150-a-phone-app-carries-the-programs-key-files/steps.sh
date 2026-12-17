#!/bin/sh
# Runs the builds' copy filter on a folder holding key files, and lists what went in.
here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../../.." && pwd)
T=$(mktemp -d "${TMPDIR:-/tmp}/q2150.XXXXXX"); trap 'rm -rf "$T"' EXIT
mkdir -p "$T/prog/certs" "$T/prog/config" "$T/out"
cp "$here/main.qwe" "$T/prog/main.qwe"
keys="server.key certs/tls.key signing.pem id_ed25519 keystore.jks app.p12 config/credentials.json service-account.json secrets.toml .env"
for f in $keys; do echo "not for the app: $f" > "$T/prog/$f"; done
sed -n '/^app_copy_program()/,/^}/p' "$root/mobile/app-config.sh" > "$T/copy.sh"
( . "$T/copy.sh"; app_copy_program "$T/prog" "$T/out" ) 2>&1 | sed "s#$T#T#g"
n=0; for f in $keys; do [ -f "$T/out/$f" ] && { echo "in the app: $f"; n=$((n+1)); }; done
echo "bundled key files: $n"
