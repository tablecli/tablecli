#!/usr/bin/env bash
# Benchmarks for tablecli: binary size, startup, time and peak memory for
# small and large results, and the TUI's memory with a result on screen.
#
#   scripts/bench.sh            # SQLite only
#   scripts/bench.sh --postgres # also Postgres (a throwaway Docker container,
#                               # or TABLECLI_BENCH_POSTGRES_URL)
#   TABLECLI_BIN=$(command -v tablecli) scripts/bench.sh   # an installed binary
#
# Needs: macOS or Linux, a release build (built here unless TABLECLI_BIN
# names a binary), sqlite3, perl,
# expect, /usr/bin/time; Docker
# or a Postgres URL for --postgres. Prints a Markdown table; each figure is
# the median of RUNS runs (default 5). Nothing is written outside a
# temporary directory, which is removed at the end.
set -euo pipefail

RUNS=${RUNS:-5}
ROWS=${ROWS:-1000000}
POSTGRES=0
[[ "${1:-}" == "--postgres" ]] && POSTGRES=1

cd "$(dirname "$0")/.."
if [[ -n "${TABLECLI_BIN:-}" ]]; then
    BIN=$TABLECLI_BIN
else
    cargo build --release --quiet --bin tablecli
    BIN="$PWD/target/release/tablecli"
fi
TMP=$(mktemp -d)
CONTAINER=""
cleanup() {
    [[ -n "$CONTAINER" ]] && docker rm -f "$CONTAINER" >/dev/null 2>&1 || true
    rm -rf "$TMP"
}
trap cleanup EXIT
# Keep the user's settings, history and keychain out of it (Docker keeps
# its own config).
export DOCKER_CONFIG="${DOCKER_CONFIG:-$HOME/.docker}"
export XDG_CONFIG_HOME="$TMP/config" XDG_STATE_HOME="$TMP/state" XDG_DATA_HOME="$TMP/data"
export HOME="$TMP/home"
mkdir -p "$HOME"

# Wall-clock seconds of one run of "$@" (its output discarded).
seconds() {
    perl -MTime::HiRes=time -e '
        open(my $out, ">&", \*STDOUT) or die;
        open(STDOUT, ">", "/dev/null"); open(STDERR, ">", "/dev/null");
        my $t = time; system(@ARGV) == 0 or exit 1;
        printf $out "%.4f\n", time - $t' "$@" </dev/null || { echo "failed: $*" >&2; exit 1; }
}

# Peak resident memory of one run of "$@", in MiB.
peak_mib() {
    if [[ "$(uname)" == Darwin ]]; then
        /usr/bin/time -l "$@" >/dev/null 2>"$TMP/time" </dev/null
        awk '/maximum resident set size/ { printf "%.1f\n", $1 / 1048576 }' "$TMP/time"
    else
        /usr/bin/time -v "$@" >/dev/null 2>"$TMP/time" </dev/null
        awk -F: '/Maximum resident set size/ { printf "%.1f\n", $2 / 1024 }' "$TMP/time"
    fi
}

# Median of RUNS runs of a measuring function.
median() {
    local fn=$1
    shift
    for _ in $(seq "$RUNS"); do "$fn" "$@"; done | sort -n | awk '{ v[NR] = $1 } END { print v[int((NR + 1) / 2)] }'
}

row() { printf '| %s | %s |\n' "$1" "$2"; }
ms() { awk -v s="$1" 'BEGIN { printf "%.0f ms", s * 1000 }'; }
s2() { awk -v s="$1" 'BEGIN { printf "%.2f s", s }'; }

# Resident memory of the TUI (MiB) showing the result of $2 on target $1:
# `expect` runs it in a pseudo-terminal, answers the queries a terminal
# would (cursor position, device attributes), types the query, runs it
# with Alt+Enter and reads the process's memory a few seconds later.
cat >"$TMP/tui.exp" <<'EXP'
set timeout 2
lassign $argv bin target sql
set stty_init "rows 50 cols 160"
log_user 0
spawn -noecho $bin $target
set pid [exp_pid]
expect {
    -re "\033\\\[6n" { send "\033\[1;1R"; exp_continue }
    -re "\033\\\[c" { send "\033\[?62c"; exp_continue }
    timeout {}
}
send -- $sql
send "\033\r"
set timeout 4
expect {
    -re "\033\\\[6n" { send "\033\[1;1R"; exp_continue }
    timeout {}
}
puts [string trim [exec ps -o rss= -p $pid]]
send "\021"
expect eof
EXP
tui_kib() {
    # A fresh home each time: no restored tabs from the previous run.
    local h
    h=$(mktemp -d "$TMP/home.XXXX")
    HOME=$h XDG_CONFIG_HOME=$h/config XDG_STATE_HOME=$h/state XDG_DATA_HOME=$h/data \
        expect "$TMP/tui.exp" "$BIN" "$1" "$2"
}
tui_mib() { median tui_kib "$1" "$2" | awk '{ printf "%.1f", $1 / 1024 }'; }

echo "Generating a SQLite database with $ROWS rows…" >&2
DB="$TMP/bench.db"
sqlite3 "$DB" <<SQL
CREATE TABLE events (id INTEGER PRIMARY KEY, name TEXT, amount REAL, created TEXT, payload TEXT);
WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < $ROWS)
INSERT INTO events
SELECT i, 'event ' || i, i * 0.25, datetime(1700000000 + i, 'unixepoch'),
       '{"user": ' || (i % 1000) || ', "tags": ["a", "b"]}'
FROM n;
SQL

echo "| Measure | tablecli |"
echo "|---|---|"
SIZE=$(wc -c <"$BIN" | awk '{ printf "%.1f MiB", $1 / 1048576 }')
row "Release binary (all default adapters)" "$SIZE"
row "Start and exit (\`--version\`)" "$(ms "$(median seconds "$BIN" --version)")"
row "Peak memory, \`--version\`" "$(median peak_mib "$BIN" --version) MiB"
row "SQLite: open, \`SELECT 1\`, print" "$(ms "$(median seconds "$BIN" "$DB" -e 'select 1')")"
row "SQLite: $ROWS rows × 5 columns to CSV" "$(s2 "$(median seconds "$BIN" "$DB" -e 'select * from events' --format csv)")"
row "SQLite: peak memory streaming $ROWS rows" "$(median peak_mib "$BIN" "$DB" -e 'select * from events' --format csv) MiB"
row "SQLite: first 10,000 of $ROWS rows" "$(ms "$(median seconds "$BIN" "$DB" -e 'select * from events' --limit 10000 --format csv)")"
row "TUI: memory with 10,000 rows on screen" "$(tui_mib "$DB" 'select * from events') MiB"

if [[ "$POSTGRES" == 1 ]]; then
    URL=${TABLECLI_BENCH_POSTGRES_URL:-}
    if [[ -z "$URL" ]]; then
        echo "Starting a Postgres container…" >&2
        CONTAINER=$(docker run -d --rm -e POSTGRES_PASSWORD=bench -e POSTGRES_HOST_AUTH_METHOD=trust \
            -p 127.0.0.1::5432 postgres:17-alpine)
        PORT=$(docker port "$CONTAINER" 5432/tcp | head -1 | sed 's/.*://')
        URL="postgres://postgres@127.0.0.1:$PORT/postgres?sslmode=disable"
        for _ in $(seq 60); do
            "$BIN" "$URL" -e 'select 1' >/dev/null 2>&1 && break
            sleep 1
        done
    fi
    "$BIN" "$URL" -e "drop table if exists bench_events; create table bench_events as
        select i as id, 'event ' || i as name, i * 0.25 as amount,
               now() - i * interval '1 second' as created,
               jsonb_build_object('user', i % 1000, 'tags', jsonb_build_array('a', 'b')) as payload
        from generate_series(1, $ROWS) i" >/dev/null
    row "Postgres: connect, \`SELECT 1\`" "$(ms "$(median seconds "$BIN" "$URL" -e 'select 1')")"
    row "Postgres: $ROWS rows × 5 columns to CSV" "$(s2 "$(median seconds "$BIN" "$URL" -e 'select * from bench_events' --format csv)")"
    row "Postgres: peak memory streaming $ROWS rows" "$(median peak_mib "$BIN" "$URL" -e 'select * from bench_events' --format csv) MiB"
    row "Postgres: first 10,000 of $ROWS rows (server-side cursor)" "$(ms "$(median seconds "$BIN" "$URL" -e 'select * from bench_events' --limit 10000 --format csv)")"
    # 1M × 100 rows, produced as they are read (a function in FROM, like
    # generate_series, is computed in full before the first row).
    row "Postgres: first 10,000 rows of a 100M-row join" "$(ms "$(median seconds "$BIN" "$URL" -e 'select e.*, k from bench_events e cross join (values (1), (2), (3), (4), (5), (6), (7), (8), (9), (10)) a(k) cross join (values (1), (2), (3), (4), (5), (6), (7), (8), (9), (10)) b(j)' --limit 10000 --format csv)")"
    "$BIN" "$URL" -e 'drop table bench_events' >/dev/null
fi
