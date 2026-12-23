#!/usr/bin/env bash
# Runs suite.sh ON the testbed, detached, sentinel on completion —
# the suite twin of testbed-gate-runner.sh (S1.4; same reasoning: a file
# has one level of quoting, an inline ssh command has three).
set -u
: "${SPG_TESTBED_LOCK:?not set; the caller passes the path of the lock command}"
cd "$(dirname "$0")/.."
export PATH=/Applications/OrbStack.app/Contents/MacOS/xbin:$PATH
LOG=/tmp/spg-suite.log
DONE=/tmp/spg-suite.done
RUNNING=target/suite/.running
if [ "${1:-}" != --locked ]; then
    # The pre-commit hook leaves the copy alone while target/suite/.running
    # names a live pid, and suite-run makes its own marker only once it is
    # built, so the copy is marked here for the whole wait for the job
    # lock. The exec keeps this pid, which the launch records.
    mkdir -p "$RUNNING"
    printf 'pid %s\ntier %s\nhost %s\n' "$$" "$1" "$(hostname -s)" > "$RUNNING/owner"
    exec "$SPG_TESTBED_LOCK" heavy --key "spg:suite:$1" bash "$0" --locked "$$" "$@"
fi
waited_as=$2
shift 2
# suite-run refuses a marker held by a live pid other than its parent run
[ "$(sed -n 's/^pid //p' "$RUNNING/owner" 2>/dev/null)" != "$waited_as" ] || rm -rf "$RUNNING"
[ -f "$LOG" ] && mv -f "$LOG" "$LOG.prev"
rm -f "$DONE"
scripts/suite.sh "$@" > "$LOG" 2>&1
echo "SUITE EXIT=$?" >> "$LOG"
touch "$DONE"
