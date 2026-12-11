# Two buyers at once for one ticket, on each database found on this machine.
T=$(mktemp -d /tmp/q1830.XXXXXX)
PGBIN=${QUILLO_TEST_PG_BIN:-$(dirname "$(command -v pg_ctl 2>/dev/null || echo /nowhere/pg_ctl)")}
MYBIN=${QUILLO_TEST_MYSQL_BIN:-/opt/homebrew/bin}
QP=""; MP=""; PGUP=""
stop() {
    [ -n "$QP" ] && kill "$QP" 2>/dev/null
    [ -n "$PGUP" ] && "$PGBIN/pg_ctl" -D "$T/pg" -m immediate stop >/dev/null 2>&1
    [ -n "$MP" ] && kill "$MP" 2>/dev/null && wait "$MP" 2>/dev/null
    rm -rf "$T"
}
trap stop EXIT
port() { node -e 'const s=require("net").createServer().listen(0,"127.0.0.1",()=>{console.log(s.address().port);s.close()})'; }
up() { i=0; while [ $i -lt 100 ]; do nc -z 127.0.0.1 "$1" 2>/dev/null && return 0; i=$((i+1)); sleep 0.1; done; return 1; }

buyers() { # name, database
    P=$(port)
    Q1830_DB="$2" "$QUILLO" run main.qwe --port "$P" >"$T/$1.log" 2>&1 &
    QP=$!
    up "$P" || { echo "$1: quillo did not start"; cat "$T/$1.log"; return; }
    for rt in naive serializable locked guarded; do
        # SQLite has no `for update`, and needs none.
        [ "$1" = sqlite ] && [ "$rt" = locked ] && continue
        curl -s -o /dev/null -X POST "http://127.0.0.1:$P/reset"
        curl -s -o /dev/null -X POST "http://127.0.0.1:$P/$rt?buyer=1" & c1=$!
        curl -s -o /dev/null -X POST "http://127.0.0.1:$P/$rt?buyer=2" & c2=$!
        wait $c1 $c2
        echo "$1 $rt: sold $(curl -s "http://127.0.0.1:$P/sold") of 1"
    done
    kill "$QP"; wait "$QP" 2>/dev/null; QP=""
}

buyers sqlite "$T/tickets.db"

if [ -x "$PGBIN/initdb" ]; then
    PGP=$(port)
    "$PGBIN/initdb" -D "$T/pg" -U postgres -A trust >/dev/null 2>&1
    "$PGBIN/pg_ctl" -D "$T/pg" -o "-p $PGP -c listen_addresses=127.0.0.1 -c unix_socket_directories=''" -l "$T/pg.log" -w start >/dev/null 2>&1 && PGUP=1
    if [ -n "$PGUP" ]; then buyers postgres "postgres://postgres@127.0.0.1:$PGP/postgres"; else echo "postgres: did not start"; fi
else
    echo "postgres: skipped (no initdb in QUILLO_TEST_PG_BIN or on the PATH)"
fi

if [ -x "$MYBIN/mariadbd" ] && [ -x "$MYBIN/mariadb-install-db" ]; then
    MYP=$(port); mkdir -p "$T/mytmp"
    "$MYBIN/mariadb-install-db" --no-defaults --datadir="$T/my" --tmpdir="$T/mytmp" --auth-root-authentication-method=normal --skip-test-db >/dev/null 2>&1
    "$MYBIN/mariadbd" --no-defaults --datadir="$T/my" --port="$MYP" --bind-address=127.0.0.1 --socket="$T/s" --pid-file="$T/pid" --log-error="$T/my.log" --tmpdir="$T/mytmp" --skip-grant-tables >/dev/null 2>&1 &
    MP=$!
    if up "$MYP" && "$MYBIN/mariadb" --no-defaults -h 127.0.0.1 -P "$MYP" -u root -e "create database q1830" 2>"$T/my.err"; then
        buyers mariadb "mysql://root@127.0.0.1:$MYP/q1830"
        # MariaDB before 11.6, and MySQL: an update of a row changed since the snapshot goes through.
        if "$MYBIN/mariadb" --no-defaults -h 127.0.0.1 -P "$MYP" -u root -e "set global innodb_snapshot_isolation = off" 2>/dev/null; then
            buyers mariadb-snapshot-off "mysql://root@127.0.0.1:$MYP/q1830"
        else
            echo "mariadb-snapshot-off: skipped (this server has no innodb_snapshot_isolation)"
        fi
    else
        echo "mariadb: did not start"; cat "$T/my.err" 2>/dev/null
    fi
else
    echo "mariadb: skipped (no mariadbd in QUILLO_TEST_MYSQL_BIN or /opt/homebrew/bin)"
fi
