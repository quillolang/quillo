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
#   bundle = ["certs/ca.pem"]           # files the build would stop at as private keys, taken in
#                                       # anyway, on one line (FEEDBACK131.md, Q-2150)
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
    # What goes into the app though it looks like a private key (see app_copy_program).
    APP_BUNDLE=$(app_value bundle)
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
# bundle: `["a", "b"]` on one line, or one name; kept a name a line.
if [ -n "$APP_BUNDLE" ]; then
    case "$APP_BUNDLE" in
        \[*\])
            APP_BUNDLE=$(printf '%s' "$APP_BUNDLE" | LC_ALL=C awk '{
                s = substr($0, 2, length($0) - 2)
                while (match(s, /^[ \t]*("[^"]*"|\047[^\047]*\047)[ \t]*(,|$)/)) {
                    v = substr(s, 1, RLENGTH); s = substr(s, RLENGTH + 1)
                    sub(/^[ \t]*["\047]/, "", v); sub(/["\047][ \t]*,?$/, "", v)
                    if (v != "") print v
                }
                if (s !~ /^[ \t]*$/) print "\001"
            }') ;;
        \[*) APP_BUNDLE=$(printf '\001') ;;
    esac
    case "$APP_BUNDLE" in
        *$(printf '\001')*) app_fail 'bundle is a list of files on one line, like bundle = ["certs/ca.pem"]' ;;
    esac
    APP_BUNDLE=$(printf '%s\n' "$APP_BUNDLE" | sed 's#^\./##')
fi
# An env.NAME whose words say it is a secret: said, with no value, and taken. A public key, such as
# a browser maps key, has KEY in its name too, so KEY alone says nothing (FEEDBACK131.md, Q-2150,
# decided 2026-12-17; branch feedback131).
if [ -n "$APP_CONFIG" ]; then
    LC_ALL=C sed -n 's/^[[:space:]]*env\.\([A-Za-z_][A-Za-z0-9_]*\)[[:space:]]*=.*/\1/p' "$APP_CONFIG" | while read -r n; do
        case "_$(printf '%s' "$n" | tr 'a-z' 'A-Z')_" in
            *_SECRET_*|*_SECRETS_*|*_PASSWORD_*|*_TOKEN_*|*_PRIVATE_*)
                echo "app.toml: env.$n goes into the app as it is written, and anyone who installs the app can read it: a secret stays on a server of yours" >&2 ;;
        esac
    done
fi
export APP_NAME APP_ID APP_VERSION APP_BUILD APP_ICON APP_MAIN APP_CONFIG APP_SITE APP_BACKGROUND APP_BUNDLE

# What of the program's folder goes into the app, for both systems: everything but what is
# the server's or the machine's. A `.env` holds a server's secrets and every app can be
# unzipped, so it stays out, as do `.git/` (the program's history, old secrets included),
# `.quillo/` and any other dotfile; databases, `uploads/` and a program of its own in a
# subfolder too. What is left out is said (FEEDBACK33.md, Q-407; branch feedback27-35-fixes).
#
# And it stops, before a file is copied, where one of them is a private key: an APK opens as a zip
# for anyone who has it, any app on the same Android phone included, and an IPA's `program/` is
# plain files. A server's TLS key, an SSH key, a keystore or a cloud account's JSON beside the code
# went into every install without a word. Known by what it holds, and by the names such files have;
# app.toml's `bundle` takes one in anyway (FEEDBACK131.md, Q-2150, decided 2026-12-17; branch
# feedback131). What a file holds is never said.
app_copy_program() {
    from=$1; to=$2
    skip=$(cd "$from" && find . -mindepth 2 -name main.qwe -exec dirname {} \; | sed 's#^\./##')
    left=$(cd "$from" && find . \( -name '.*' ! -name '.' ! -name '.well-known' \) -prune -print | sed 's#^\./##' | sort | tr '\n' ' ' | sed 's/ *$//')
    files=$(cd "$from" && find . \( -name '.*' ! -name '.' ! -name '.well-known' \) -prune -o -type f \
        ! -name '*.db' ! -name '*.db-wal' ! -name '*.db-shm' ! -name '*.sqlite' ! -path './uploads/*' -print \
        | while read -r f; do
            rel=${f#./}; keep=1
            for s in $skip; do case "$rel" in ("$s"/*) keep="";; esac; done
            [ -z "$keep" ] || printf '%s\n' "$rel"
          done)
    # The text files with a word of a key in them, read whole below. (None is no failure: both
    # builds run under `set -e`.)
    worded=$(cd "$from" && printf '%s\n' "$files" | tr '\n' '\0' | LC_ALL=C xargs -0 grep -lE 'PRIVATE KEY|PuTTY-User-Key-File|"private_key"|"kty"' /dev/null 2>/dev/null || true)
    key_text() {
        LC_ALL=C awk 'BEGIN { RS = "\003" }
            # Forty characters of base64 and more, as a key has and "..." in a text about one has not.
            function body(s) {
                gsub(/\\[rn]/, "\n", s); gsub(/["\047`, \t\r]/, "", s)
                while (sub(/^\n*[A-Za-z][A-Za-z-]*:[^\n]*\n/, "", s)) ;
                sub(/^\n+/, "", s)
                return match(s, /^[A-Za-z0-9+\/=]+/) && RLENGTH >= 40
            }
            function value(s, key,   v) {
                if (!match(s, "\"" key "\"[ \t\r\n]*:[ \t\r\n]*\"[^\"]*")) return 0
                v = substr(s, RSTART, RLENGTH); sub(/^"[^"]*"[ \t\r\n]*:[ \t\r\n]*"/, "", v)
                return length(v)
            }
            {
                if ($0 ~ /^PuTTY-User-Key-File-/) { print "a PuTTY private key"; exit }
                s = $0
                while (match(s, /-----BEGIN ([A-Z0-9]+ )*PRIVATE KEY( BLOCK)?-----/)) {
                    s = substr(s, RSTART + RLENGTH)
                    if (body(substr(s, 1, 4096))) { print "a private key"; exit }
                }
                if ($0 ~ /^[ \t\r\n]*[{[]/) {
                    if (value($0, "private_key") >= 20) { print "credentials with a private key"; exit }
                    if ($0 ~ /"kty"/ && (value($0, "d") >= 20 || ($0 ~ /"kty"[ \t\r\n]*:[ \t\r\n]*"oct"/ && value($0, "k") >= 16))) { print "a private key (JWK)"; exit }
                }
            }' "$1"
    }
    # A DER file by its first bytes: SEQUENCE, its length, then the version a key or a PKCS#12 begins with.
    key_bytes() {
        h=$(od -An -tx1 -N 16 "$1" | tr -d ' \n')
        case "$h" in
            feedfeed*|cececece*) echo "a Java keystore"; return ;;
            3080*|30[0-7]*) h=${h#????} ;;
            3081*) h=${h#??????} ;;
            3082*) h=${h#????????} ;;
            3083*) h=${h#??????????} ;;
            *) return ;;
        esac
        case "$h" in
            020103*) echo "a PKCS#12 keystore" ;;
            02010030*|02010002*|02010104*) echo "a private key" ;;
        esac
    }
    # Three passes over the list, not a process for each file: the words, the first bytes, the names.
    byted=$(cd "$from" && printf '%s\n' "$files" | tr '\n' '\0' | LC_ALL=C xargs -0 grep -laE "$(printf '^0[\200-\203]|^0.\002\001|^\376\355\376\355|^\316\316\316\316')" /dev/null 2>/dev/null || true)
    found=$({
        printf '%s\n' "$worded" | while read -r rel; do
            [ -z "$rel" ] || { why=$(key_text "$from/$rel"); [ -z "$why" ] || printf '%s\t%s\n' "$rel" "$why"; }
        done
        printf '%s\n' "$byted" | while read -r rel; do
            [ -z "$rel" ] || { why=$(key_bytes "$from/$rel"); [ -z "$why" ] || printf '%s\t%s\n' "$rel" "$why"; }
        done
        printf '%s\n' "$files" | LC_ALL=C awk '{
            n = split(tolower($0), part, "/"); b = part[n]
            if (b ~ /\.(key|p8|p12|pfx|jks|keystore|ppk)$/ || b ~ /^id_(rsa|dsa|ecdsa|ed25519)$/) print $0 "\tnamed as a private key is"
            else if (b == "credentials.json" || b ~ /^service[-_]account.*\.json$/ || (b ~ /^secrets\./ && b !~ /\.(qwe|css|js|mjs|html|svg|png|jpg|jpeg|webp|gif)$/)) print $0 "\tnamed as credentials are"
        }'
    } | LC_ALL=C sort | awk -F '\t' '!seen[$1]++')
    # app.toml's own word for it; a name in it that is no file of these is a mistake, and said.
    taken=""; stop=""
    if [ -n "$APP_BUNDLE" ]; then
        missing=$(printf '%s\n' "$APP_BUNDLE" | while read -r b; do printf '%s\n' "$files" | grep -qxF -- "$b" || printf ' "%s"' "$b"; done)
        [ -z "$missing" ] || { echo "app.toml: bundle names$missing, which is not among the files that go into the app" >&2; return 1; }
    fi
    if [ -n "$found" ]; then
        stop=$(printf '%s\n' "$found" | while IFS="$(printf '\t')" read -r rel why; do
            printf '%s\n' "$APP_BUNDLE" | grep -qxF -- "$rel" || printf '  %s: %s\n' "$rel" "$why"; done)
        taken=$(printf '%s\n' "$found" | while IFS="$(printf '\t')" read -r rel why; do
            ! printf '%s\n' "$APP_BUNDLE" | grep -qxF -- "$rel" || printf ' %s' "$rel"; done)
    fi
    if [ -n "$stop" ]; then
        first=$(printf '%s\n' "$stop" | sed -n '1s/^  \(.*\): [^:]*$/\1/p')
        {
            echo "the app was not built: anyone who installs an app can read every file in it, and the program's folder holds what stays private:"
            printf '%s\n' "$stop"
            echo "Keep such a file outside the folder. One that everyone may have goes in by its name in app.toml: bundle = [\"$first\"]"
        } >&2
        return 1
    fi
    printf '%s\n' "$files" | while read -r rel; do
        [ -n "$rel" ] || continue
        case "$rel" in */*) into=${rel%/*} ;; *) into=. ;; esac
        [ -d "$to/$into" ] || mkdir -p "$to/$into"
        cp "$from/$rel" "$to/$rel"
    done
    echo "   $(find "$to" -type f | wc -l | tr -d ' ') files${left:+, leaving out: $left}${skip:+, and the programs in $(echo $skip | tr '\n' ' ')}"
    [ -z "$taken" ] || echo "   taken in as app.toml's bundle says:$taken"
    case " $left " in *" .env "*|*" .env."*) echo "   a .env is the server's: put public values in app.toml as env.NAME = \"...\"";; esac
}
