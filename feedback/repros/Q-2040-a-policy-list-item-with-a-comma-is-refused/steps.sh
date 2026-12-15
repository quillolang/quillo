# A policy whose list has an item with a comma in it, as `quillo policy` reads it.
T=$(mktemp -d /tmp/q2040.XXXXXX)
trap 'rm -rf "$T"' EXIT
cp main.qwe "$T/main.qwe"
printf '[fs]\npaths = ["/srv/reports, 2026", "/srv/other"]\n' > "$T/quillo.policy"
cd "$T" && env -u QUILLO_POLICY -u QUILLO_POLICY_PATH "$QUILLO" policy main.qwe 2>&1 | grep -E "fs.paths|is not true"
