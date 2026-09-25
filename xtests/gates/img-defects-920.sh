#!/usr/bin/env bash
# Which of the defects fixed in 9.2.0 does an image carry?
#   xtests/gates/img-defects-920.sh <image>
# Each line compares the image's answer with PostgreSQL 18's / MySQL 9.7's
# (measured, see .claude/state/engine-lock-split-design.md). Measured
# 2026-09-25: goliakk/spg:9.1.0 carries all nine; a candidate built from
# 1bc8644f carries none.
set -uo pipefail
IMG=${1:?image}
start() {
  CID=$(docker run -d -p 127.0.0.1::5432 -p 127.0.0.1::3306 -e POSTGRES_USER=u -e POSTGRES_PASSWORD=p \
        -e SPG_MYSQLWIRE_ADDR=0.0.0.0:3306 "$IMG")
  PORT=$(docker port "$CID" 5432/tcp | head -1 | awk -F: '{print $NF}')
  MPORT=$(docker port "$CID" 3306/tcp | head -1 | awk -F: '{print $NF}')
  for _ in $(seq 1 100); do PGPASSWORD=p psql -h 127.0.0.1 -p "$PORT" -U u -d d -XtAqc 'select 1' >/dev/null 2>&1 && return; sleep 0.2; done
  echo "server did not start"; docker logs "$CID" | tail -5
}
restart() {
  docker kill "$CID" >/dev/null; docker start "$CID" >/dev/null
  PORT=$(docker port "$CID" 5432/tcp | head -1 | awk -F: '{print $NF}')
  MPORT=$(docker port "$CID" 3306/tcp | head -1 | awk -F: '{print $NF}')
  for _ in $(seq 1 100); do PGPASSWORD=p psql -h 127.0.0.1 -p "$PORT" -U u -d d -XtAqc 'select 1' >/dev/null 2>&1 && return; sleep 0.2; done
}
stop() { docker rm -f "$CID" >/dev/null; }
q() { PGPASSWORD=p psql -h 127.0.0.1 -p "$PORT" -U u -d d -XtAq "$@" 2>/dev/null; }
verdict() { if [ "$2" = "$3" ]; then echo "  $1: ok ($2)"; else echo "  $1: DEFECT (got $2, PostgreSQL/MySQL: $3)"; fi; }
echo "== $IMG"

start
q -c "CREATE TABLE t (id int PRIMARY KEY)"
printf "BEGIN;\nINSERT INTO t VALUES (1);\nINSERT INTO t VALUES (1);\nCOMMIT;\n" | q >/dev/null
live=$(q -c "SELECT count(*) FROM t"); restart; after=$(q -c "SELECT count(*) FROM t")
verdict "D1 aborted COMMIT after restart (live $live)" "$after" 0
stop

start
q -c "CREATE TABLE lk (id int PRIMARY KEY, v int); INSERT INTO lk VALUES (1,0)"
(printf "BEGIN;\nUPDATE lk SET v=1 WHERE id=1;\nSELECT pg_sleep(1.5);\nCOMMIT;\n" | q >/dev/null &); sleep 0.4
printf "SET lock_timeout = 200;\nBEGIN;\nINSERT INTO lk VALUES (2,0);\nUPDATE lk SET v=2 WHERE id=1;\nCOMMIT;\n" | q >/dev/null; sleep 1.5
verdict "D5 COMMIT after a lock timeout" "$(q -c "SELECT string_agg(id::text, ',' ORDER BY id) FROM lk")" 1
stop

start
q -c "CREATE TABLE p (id int PRIMARY KEY); CREATE TABLE c (pid int REFERENCES p (id) DEFERRABLE INITIALLY DEFERRED); INSERT INTO p VALUES (1)"
(printf "BEGIN;\nINSERT INTO c VALUES (1);\nSELECT pg_sleep(1);\nCOMMIT;\n" | q >/dev/null &); sleep 0.4
q -c "DELETE FROM p WHERE id = 1" >/dev/null; sleep 1.2
verdict "D3 deferred FK orphan (children)" "$(q -c "SELECT count(*) FROM c")" 0
stop

start
q -c "CREATE TABLE v (n int, t timestamptz, r float8, g uuid, u uuid)"
q -c "INSERT INTO v VALUES (1, now(), random(), gen_random_uuid(), uuidv7())"
q -c "BEGIN; INSERT INTO v VALUES (2, now(), random(), gen_random_uuid(), uuidv7()); COMMIT;"
printf "BEGIN;\nSELECT pg_sleep(0.02);\nINSERT INTO v VALUES (3, now(), random(), gen_random_uuid(), uuidv7());\nCOMMIT;\n" | q >/dev/null
live=$(q -c "SELECT md5(string_agg(v::text, '|' ORDER BY n)) FROM v"); restart
after=$(q -c "SELECT md5(string_agg(v::text, '|' ORDER BY n)) FROM v")
[ "$live" = "$after" ] && echo "  D6 clock/random values after restart: ok" || { echo "  D6 clock/random values after restart: DEFECT"; }
stop

start
q -c "CREATE TABLE w (t timestamptz)"
res=$(printf "BEGIN;\nSELECT pg_sleep(0.03);\nINSERT INTO w VALUES (now()) \\\\bind \\\\g\nSELECT (t = now())::text FROM w;\nCOMMIT;\n" | q | tail -1)
verdict "D6b extended-protocol now() in a transaction equals the transaction's" "$res" true
stop

start
q -c "CREATE TABLE j (id int PRIMARY KEY); INSERT INTO j VALUES (1),(2)"
(printf "BEGIN;\nSELECT * FROM (SELECT id FROM j WHERE id = 1 FOR UPDATE) s;\nSELECT pg_sleep(1);\nCOMMIT;\n" | q >/dev/null &); sleep 0.4
r=$(q -c "BEGIN; SELECT id FROM j WHERE id = 1 FOR UPDATE NOWAIT; COMMIT;" 2>&1 >/dev/null; echo "rc=$?")
got=$(printf "BEGIN;\nSELECT id FROM j WHERE id = 1 FOR UPDATE NOWAIT;\nCOMMIT;\n" | PGPASSWORD=p psql -h 127.0.0.1 -p "$PORT" -U u -d d -XtAq 2>&1 | grep -c "could not obtain lock")
verdict "D4 FOR UPDATE inside a FROM subquery locks (NOWAIT refused)" "$got" 1
sleep 1; stop

start
q -c "CREATE TABLE a (id int)"
(printf "BEGIN;\nINSERT INTO a VALUES (1);\nSELECT pg_sleep(1);\nCOMMIT;\n" | q >/dev/null &); sleep 0.3
got=$(PGPASSWORD=p psql -h 127.0.0.1 -p "$PORT" -U u -d d -XtAq -c "COMMIT" 2>&1 | grep -c ERROR)
verdict "W bare COMMIT beside another open transaction is not an error" "$got" 0
sleep 1; stop

start
q -c "CREATE TABLE av (id int PRIMARY KEY); INSERT INTO av SELECT generate_series(1,3000)"
(printf "BEGIN;\nINSERT INTO av VALUES (100000);\nSELECT pg_sleep(4);\nROLLBACK;\n" | q >/dev/null &); sleep 0.3
q -c "DELETE FROM av WHERE id <= 2500" >/dev/null; sleep 3
verdict "AV autovacuum beside an open transaction (runs)" "$(q -c "SELECT (autovacuum_count > 0)::text FROM pg_stat_user_tables WHERE relname = 'av'")" true
sleep 1.5; stop

start
my() {
  # Linux reaches a port bound to the host's loopback only on the host
  # network; Docker Desktop reaches it through host.docker.internal.
  if [ "$(uname)" = Linux ]; then
    docker run --rm -i --network host mysql:9 mysql --force -h127.0.0.1 -P"$MPORT" -uu -pp -N 2>/dev/null
  else
    docker run --rm -i mysql:9 mysql --force -hhost.docker.internal -P"$MPORT" -uu -pp -N 2>/dev/null
  fi
}
printf "CREATE TABLE sp (id INT PRIMARY KEY);\nBEGIN;\nINSERT INTO sp VALUES (1);\nINSERT INTO sp VALUES (1);\nINSERT INTO sp VALUES (2);\nCOMMIT;\n" | my >/dev/null
verdict "D2 MySQL: a failed statement undoes only itself" "$(printf "SELECT count(*) FROM sp;\n" | my | tail -1)" 2
stop
