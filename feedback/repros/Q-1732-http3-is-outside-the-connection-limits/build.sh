# Builds the HTTP/3 client once (offline, from the crates Quillo pins), into the repo's target/.
cd "$(dirname "$0")/h3client" && CARGO_TARGET_DIR=../../../../target/repro-h3client cargo build --release --offline -q
