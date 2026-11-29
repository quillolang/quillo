#!/usr/bin/env bash
set -euo pipefail

DIR="$(cd "$(dirname "$0")" && pwd)"
ROOT="$(cd "$DIR/../.." && pwd)"

if [[ -n "${QUILLO:-}" ]]; then
  BIN="$QUILLO"
elif [[ -x "$ROOT/target/debug/quillo" && ( ! -x "$ROOT/target/release/quillo" || "$ROOT/target/debug/quillo" -nt "$ROOT/target/release/quillo" ) ]]; then
  BIN="$ROOT/target/debug/quillo"
elif [[ -x "$ROOT/target/release/quillo" ]]; then
  BIN="$ROOT/target/release/quillo"
elif [[ -x "$ROOT/target/debug/quillo" ]]; then
  BIN="$ROOT/target/debug/quillo"
else
  BIN="quillo"
fi

mkdir -p "$DIR/data" "$DIR/certs" "$DIR/.quillo"

# Keep private keys and session secret readable by owner only.
(
  umask 077
  if [[ ! -f "$DIR/.quillo/lab.secret" ]]; then
    openssl rand -hex 32 > "$DIR/.quillo/lab.secret"
  fi
  if [[ ! -f "$DIR/certs/ca.crt" || ! -f "$DIR/certs/ca.key" ]]; then
    openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:prime256v1 \
      -nodes -keyout "$DIR/certs/ca.key" -out "$DIR/certs/ca.crt" \
      -days 365 -subj "/CN=Quillo Protocol Lab Dev CA" \
      -addext "basicConstraints=critical,CA:TRUE" \
      -addext "keyUsage=critical,keyCertSign,cRLSign" \
      -addext "subjectKeyIdentifier=hash" 2>/dev/null
  fi
  if [[ ! -f "$DIR/certs/dev.crt" || ! -f "$DIR/certs/dev.key" ]]; then
    openssl req -newkey ec -pkeyopt ec_paramgen_curve:prime256v1 \
      -nodes -keyout "$DIR/certs/dev.key" -out "$DIR/certs/dev.csr" \
      -subj "/CN=localhost" 2>/dev/null
    cat > "$DIR/certs/dev.ext" <<'EOF'
basicConstraints=critical,CA:FALSE
keyUsage=critical,digitalSignature,keyEncipherment
extendedKeyUsage=serverAuth
subjectKeyIdentifier=hash
authorityKeyIdentifier=keyid,issuer
subjectAltName=DNS:localhost,IP:127.0.0.1
EOF
    openssl x509 -req -in "$DIR/certs/dev.csr" \
      -CA "$DIR/certs/ca.crt" -CAkey "$DIR/certs/ca.key" -CAcreateserial \
      -out "$DIR/certs/dev.crt" -days 365 \
      -extfile "$DIR/certs/dev.ext" 2>/dev/null
    rm -f "$DIR/certs/dev.csr" "$DIR/certs/dev.ext"
  fi
)

chmod 600 "$DIR/certs/ca.key" "$DIR/certs/dev.key" "$DIR/.quillo/lab.secret" 2>/dev/null || true

export SESSION_SECRET="${SESSION_SECRET:-$(cat "$DIR/.quillo/lab.secret")}"
export QUILLO_SECRET="${QUILLO_SECRET:-$SESSION_SECRET}"

PIDS=()
cleanup() {
  for p in "${PIDS[@]:-}"; do
    kill "$p" 2>/dev/null || true
  done
}
trap cleanup EXIT INT TERM

"$BIN" run --port "${H2C_PORT:-8081}" --no-wt --max-body 65536 --max-compute 1s "$DIR/upstream.qwe" >/tmp/quillo-lab-upstream.log 2>&1 &
PIDS+=($!)

export LAB_H2C_URL="http://127.0.0.1:${H2C_PORT:-8081}"
export LAB_HTTPS_URL="https://127.0.0.1:${HTTPS_PORT:-8443}"
export LAB_CA="certs/ca.crt"

if [[ "${LAB_LIMER:-0}" == "1" ]]; then
  LIMER_BIN="${LIMER:-$ROOT/../limer/limer}"
  export LAB_LIMER_EDGE_PORT="${LAB_LIMER_EDGE_PORT:-9443}"
  export LAB_LIMER_UPSTREAM="${H2C_PORT:-8081}"
  export LAB_TLS_CERT="$DIR/certs/dev.crt"
  export LAB_TLS_KEY="$DIR/certs/dev.key"
  "$LIMER_BIN" run -c "$DIR/Limerfile" >/tmp/quillo-lab-limer.log 2>&1 &
  PIDS+=($!)
fi

EXTRA_FLAGS=()
if [[ "${LAB_WATCH:-0}" == "1" ]]; then
  EXTRA_FLAGS+=(--watch)
fi

"$BIN" run \
  ${EXTRA_FLAGS[@]+"${EXTRA_FLAGS[@]}"} \
  --https \
  --tls-cert "$DIR/certs/dev.crt" \
  --tls-key "$DIR/certs/dev.key" \
  --port "${HTTPS_PORT:-8443}" \
  --wt-port "${WT_PORT:-8444}" \
  --max-body 65536 \
  --max-compute 2s \
  "$DIR/main.qwe"
