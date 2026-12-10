# The app around a Quillo program: read from app.toml in the program's folder by
# ios/build.sh and android/build.sh (sourced, with $prog set). Flat TOML, one key a line:
#
#   name = "Fieldbook"                  # under the icon
#   id = "org.example.fieldbook"        # the bundle id / application id, never changed once published
#   version = "1.0.0"                   # what people see in the store
#   build = 1                           # a whole number, higher for each upload to a store
#   icon = "icon.png"                   # 1024 x 1024 PNG, no transparency (default: Quillo's)
#   main = "mobile.qwe"                 # the file the app starts from (default: main.qwe)
#   site = "https://app.example.com"    # a site of yours the web view may open, with the bridge
#   env.API_URL = "https://app.example.com"   # what env("API_URL") gives on the phone: public,
#                                       # as everything in the app is (FEEDBACK33.md, Q-406)
#
# Sets APP_NAME, APP_ID, APP_VERSION, APP_BUILD, APP_ICON (a path), APP_MAIN and APP_CONFIG
# (the file, or empty when there is none and the defaults are used).

app_value() {
    # The key's first line, `key = "value"`, `key = 'value'` or `key = value`, read as Quillo reads
    # it (src/pwa.rs), so that the app and the installable site show one name: a `#` in quotes is
    # no comment, TOML's escapes are read (\" \\ \n \t \uXXXX...), spaces and a CR at the end are
    # left out, and so is a byte-order mark; a string never closed is what it holds. The sed it
    # replaces gave `"Shop` for "Shop #1" and kept the quotes before a CR (FEEDBACK67.md, B.1,
    # review; branch pwa). Bytes, so that an escape gives its character's UTF-8 in any awk.
    LC_ALL=C awk -v key="$1" '
        function hex(h,   i, c, n) {
            n = 0
            for (i = 1; i <= length(h); i++) {
                c = index("0123456789abcdef", tolower(substr(h, i, 1)))
                if (c == 0) return -1
                n = n * 16 + c - 1
            }
            return n
        }
        function utf8(n) {
            if (n < 128) return sprintf("%c", n)
            if (n < 2048) return sprintf("%c%c", 192 + int(n / 64), 128 + n % 64)
            if (n < 65536) return sprintf("%c%c%c", 224 + int(n / 4096), 128 + int(n / 64) % 64, 128 + n % 64)
            return sprintf("%c%c%c%c", 240 + int(n / 262144), 128 + int(n / 4096) % 64, 128 + int(n / 64) % 64, 128 + n % 64)
        }
        function value(v,   q, s, i, n, c, len, cp) {
            q = substr(v, 1, 1)
            if (q == "\"") {
                s = ""
                n = length(v)
                for (i = 2; i <= n; i++) {
                    c = substr(v, i, 1)
                    if (c == "\"") return s
                    if (c != "\\") { s = s c; continue }
                    c = substr(v, ++i, 1)
                    if (c == "n") s = s "\n"
                    else if (c == "t") s = s "\t"
                    else if (c == "r") s = s "\r"
                    else if (c == "b") s = s "\b"
                    else if (c == "f") s = s "\f"
                    else if (c == "u" || c == "U") {
                        len = c == "u" ? 4 : 8
                        cp = length(substr(v, i + 1, len)) == len ? hex(substr(v, i + 1, len)) : -1
                        if (cp >= 0 && cp <= 1114111 && (cp < 55296 || cp > 57343)) { s = s utf8(cp); i += len }
                        else s = s c
                    }
                    else s = s c
                }
                return s
            }
            if (q == "\047") {
                v = substr(v, 2)
                i = index(v, "\047")
                return i ? substr(v, 1, i - 1) : v
            }
            sub(/#.*/, "", v)
            sub(/[ \t]+$/, "", v)
            return v
        }
        NR == 1 && substr($0, 1, 3) == "\357\273\277" { $0 = substr($0, 4) }
        {
            line = $0
            sub(/^[ \t]+/, "", line)
            sub(/[ \t\r]+$/, "", line)
            n = length(key)
            if (substr(line, 1, n) == key) rest = substr(line, n + 1)
            else if (substr(line, 1, n + 2) == "\"" key "\"" || substr(line, 1, n + 2) == "\047" key "\047") rest = substr(line, n + 3)
            else next
            sub(/^[ \t]+/, "", rest)
            if (substr(rest, 1, 1) != "=") next
            rest = substr(rest, 2)
            sub(/^[ \t]+/, "", rest)
            printf "%s", value(rest)
            exit
        }
    ' "$APP_CONFIG"
}

APP_CONFIG=""
[ -f "$prog/app.toml" ] && APP_CONFIG="$prog/app.toml"
if [ -n "$APP_CONFIG" ]; then
    APP_NAME=$(app_value name); APP_ID=$(app_value id); APP_VERSION=$(app_value version)
    APP_BUILD=$(app_value build); APP_ICON=$(app_value icon)
    # One codebase, a file for each platform (FEEDBACK20.md, Q-169; branch feedback20-fixes).
    APP_MAIN=$(app_value main)
    # A site of the developer's that the web view keeps, with the bridge (FEEDBACK33.md, Q-410;
    # branch feedback27-35-fixes).
    APP_SITE=$(app_value site)
    # The colour behind the web view: on iOS the strip behind the status bar, which was
    # white over a dark page (no FEEDBACK report: found building mobile/examples/calculator,
    # 2026-12-10; branch feedback114-table). The web's key, read here as six hex digits.
    APP_BACKGROUND=$(app_value background_color)
fi
APP_NAME=${APP_NAME:-Quillo}
APP_ID=${APP_ID:-org.quillolang.app}
APP_VERSION=${APP_VERSION:-0.1.0}
APP_BUILD=${APP_BUILD:-1}
APP_MAIN=${APP_MAIN:-main.qwe}
if [ -n "$APP_ICON" ]; then
    case "$APP_ICON" in /*) ;; *) APP_ICON="$prog/$APP_ICON";; esac
else
    APP_ICON="$(cd "$(dirname "$0")/.." && pwd)/assets/icon.png"
fi

app_fail() { echo "app.toml: $1" >&2; exit 1; }
echo "$APP_ID" | grep -Eq '^[A-Za-z][A-Za-z0-9_]*(\.[A-Za-z][A-Za-z0-9_]*)+$' ||
    app_fail "id \"$APP_ID\" is not reverse-DNS, like org.example.notes (letters, digits and _, dot-separated, each part starting with a letter)"
echo "$APP_VERSION" | grep -Eq '^[0-9]+(\.[0-9]+){0,2}$' || app_fail "version \"$APP_VERSION\" is not like 1.0 or 1.2.3"
echo "$APP_BUILD" | grep -Eq '^[1-9][0-9]{0,8}$' || app_fail "build \"$APP_BUILD\" is not a whole number from 1"
[ -n "$APP_NAME" ] && [ "${#APP_NAME}" -le 30 ] || app_fail "name must be 1 to 30 characters"
[ -f "$APP_ICON" ] || app_fail "icon $APP_ICON: no such file"
echo "$APP_MAIN" | grep -Eq '^[A-Za-z0-9_][A-Za-z0-9_./-]*\.qwe$' && ! echo "$APP_MAIN" | grep -q '\.\.' ||
    app_fail "main \"$APP_MAIN\" is not a .qwe file in the program's folder, like mobile.qwe or apps/phone.qwe"
[ -f "$prog/$APP_MAIN" ] || app_fail "main $APP_MAIN: no such file in $prog"
if [ -n "$APP_SITE" ]; then
    echo "$APP_SITE" | grep -Eq '^https://[A-Za-z0-9.-]+(:[0-9]+)?$' ||
        app_fail "site \"$APP_SITE\" is an https address with no path, like https://app.example.com"
fi
# background_color: "#rgb", "#rgba", "#rrggbb" or "#rrggbbaa" (the alpha is not used: the
# app has nothing behind it). A colour by name, which a browser's manifest takes, is not
# read here: the build says so and the system's own background stays.
if [ -n "$APP_BACKGROUND" ]; then
    hex=$(printf '%s' "$APP_BACKGROUND" | tr 'A-F' 'a-f')
    case "$hex" in
        \#[0-9a-f][0-9a-f][0-9a-f]|\#[0-9a-f][0-9a-f][0-9a-f][0-9a-f])
            APP_BACKGROUND=$(printf '%s' "$hex" | sed 's/^#\(.\)\(.\)\(.\).*$/\1\1\2\2\3\3/') ;;
        \#[0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f]|\#[0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f])
            APP_BACKGROUND=$(printf '%s' "$hex" | cut -c2-7) ;;
        *)
            echo "app.toml: background_color \"$APP_BACKGROUND\" is not read by the phone builds, which take #rgb or #rrggbb: the system's background is used" >&2
            APP_BACKGROUND="" ;;
    esac
fi
export APP_NAME APP_ID APP_VERSION APP_BUILD APP_ICON APP_MAIN APP_CONFIG APP_SITE APP_BACKGROUND

# What of the program's folder goes into the app, for both systems: everything but what is
# the server's or the machine's. A `.env` holds a server's secrets and every app can be
# unzipped, so it stays out, as do `.git/` (the program's history, old secrets included),
# `.quillo/` and any other dotfile; databases, `uploads/` and a program of its own in a
# subfolder too. What is left out is said (FEEDBACK33.md, Q-407; branch feedback27-35-fixes).
app_copy_program() {
    from=$1; to=$2
    skip=$(cd "$from" && find . -mindepth 2 -name main.qwe -exec dirname {} \; | sed 's#^\./##')
    left=$(cd "$from" && find . \( -name '.*' ! -name '.' ! -name '.well-known' \) -prune -print | sed 's#^\./##' | sort | tr '\n' ' ' | sed 's/ *$//')
    (cd "$from" && find . \( -name '.*' ! -name '.' ! -name '.well-known' \) -prune -o -type f \
        ! -name '*.db' ! -name '*.db-wal' ! -name '*.db-shm' ! -name '*.sqlite' ! -path './uploads/*' -print \
        | while read -r f; do
            rel=${f#./}; keep=1
            for s in $skip; do case "$rel" in "$s"/*) keep="";; esac; done
            if [ -n "$keep" ]; then mkdir -p "$to/$(dirname "$rel")"; cp "$f" "$to/$rel"; fi
          done; true)
    echo "   $(find "$to" -type f | wc -l | tr -d ' ') files${left:+, leaving out: $left}${skip:+, and the programs in $(echo $skip | tr '\n' ' ')}"
    case " $left " in *" .env "*|*" .env."*) echo "   a .env is the server's: put public values in app.toml as env.NAME = \"...\"";; esac
}
