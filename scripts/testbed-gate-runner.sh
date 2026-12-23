#!/usr/bin/env bash
# Runs gate.sh ON the testbed, detached from the ssh session that started
# it, and drops a sentinel when it is done.
#
# A separate file rather than an inline `ssh "..."` command on purpose:
# the inline form needs three levels of quoting to get `$?` and `$PATH`
# through, and the first version of it silently failed to launch. A file
# has one level.
set -u
: "${SPG_TESTBED_LOCK:?not set; the caller passes the path of the lock command}"
cd "$(dirname "$0")/.."
export PATH=/Applications/OrbStack.app/Contents/MacOS/xbin:$PATH
LOG=/tmp/spg-gate.log
DONE=/tmp/spg-gate.done
RUNNING=target/suite/.running
if [ "${1:-}" != --locked ]; then
    # The pre-commit hook leaves the copy alone while target/suite/.running
    # names a live pid, and the launch lets the copy lock go once this
    # marker names its pid, so the copy is marked here for the wait for
    # the job lock and the whole run. The exec keeps this pid, which the
    # launch records, and the runner hands the marker on to its own pid.
    mkdir -p "$RUNNING"
    printf 'pid %s\ntier gate\nhost %s\n' "$$" "$(hostname -s)" > "$RUNNING/owner"
    exec "$SPG_TESTBED_LOCK" heavy --key spg:gate:testbed bash "$0" --locked "$$" "$@"
fi
waited_as=$2
shift 2
# a marker another run has taken since is left to it
mine() { [ "$(sed -n 's/^pid //p' "$RUNNING/owner" 2>/dev/null)" = "$1" ]; }
! mine "$waited_as" || printf 'pid %s\ntier gate\nhost %s\n' "$$" "$(hostname -s)" > "$RUNNING/owner"
# Keep the previous run's log. Starting a new one used to delete it, and a
# failure nobody had read yet went with it — which is how r1035 lost the
# detail of a red gate by reading its exit code and relaunching in the same
# breath.
[ -f "$LOG" ] && mv -f "$LOG" "$LOG.prev"
rm -f "$DONE"
scripts/gate.sh "$@" > "$LOG" 2>&1
echo "GATE EXIT=$?" >> "$LOG"
! mine $$ || rm -rf "$RUNNING"
touch "$DONE"
