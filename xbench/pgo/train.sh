#!/bin/sh
# Run an instrumented spg-server through the profile load, writing its
# profile into OUT_DIR. The release build merges it and optimises for the
# paths that run most: the extended-protocol statement path above all.
#
#   train.sh SERVER_BINARY OUT_DIR
set -eu
bin=$1
out=$2
here=$(cd "$(dirname "$0")" && pwd)
data=$(mktemp -d)
step() { echo "pgo train: $*"; }
step start "$bin"
mkdir -p "$out"
LLVM_PROFILE_FILE="$out/%p-%m.profraw" SPG_PG_ADDR=127.0.0.1:55432 LANG=en_US.utf8 \
    "$bin" 127.0.0.1:55544 "$data/spg.db" - "$data/wal.log" > "$data/server.log" 2>&1 &
pid=$!
export PGHOST=127.0.0.1 PGPORT=55432 PGUSER=postgres PGDATABASE=postgres PGSSLMODE=disable
tries=0
until psql -Xqtc 'SELECT 1' > /dev/null 2>&1; do
    tries=$((tries + 1))
    if [ "$tries" -gt 120 ]; then
        cat "$data/server.log" >&2
        exit 1
    fi
    sleep 0.5
done
step schema
psql -Xq -v ON_ERROR_STOP=1 -f "$here/schema.sql"
bench() {
    step pgbench "$@"
    pgbench -n -M prepared "$@" > /dev/null
}
bench -c 1 -t 2000 -f "$here/ingest.pgb"
bench -c 4 -j 4 -t 300 -f "$here/ingest.pgb"
step pgbench init
pgbench -i -s 1 -q > /dev/null
bench -c 1 -t 1000
bench -c 1 -t 5000 -S
bench -c 1 -t 1000 -N
bench -c 4 -j 4 -t 300
step queries
for _ in 1 2 3; do
    psql -Xq -v ON_ERROR_STOP=1 -f "$here/queries.sql" > /dev/null
done
kill -TERM "$pid"
wait "$pid" || true
rm -rf "$data"
ls "$out"/*.profraw > /dev/null
