#!/usr/bin/env bash
# test-on-mini.sh — run scripts/gate.sh on a macOS testbed runner
# instead of the dev machine, so local builds/sessions and the
# test sweep stop fighting over CPU and the cargo build lock.
#
# The runner is picked per run, staying on the one used last time while
# it has room (scripts/lib/testbed.sh). remote-sync copies the working
# tree (ignored files such as target/ never travel) to ~/work/spg-ci
# there and gate.sh runs in it. The remote keeps its own target/ between
# runs, so repeat runs build incrementally.
#
# Usage: scripts/test-on-mini.sh <gate.sh args...>
#   scripts/test-on-mini.sh e2e
#   scripts/test-on-mini.sh gates --full
#   scripts/test-on-mini.sh biz       # now supported (was previously local-only)
#
# Long runs: --detach / --result
#
#   scripts/test-on-mini.sh --detach all    # sync, start, return
#   scripts/test-on-mini.sh --result        # verdict, or "still running"
#
# A `gate.sh all` takes over twelve minutes, and an ssh that drops in the
# middle of one is not a failed run — it is a run that KEEPS GOING on the
# testbed while the caller is told it finished. r1034 lost an hour to
# that: three "completed" gates whose logs stopped mid-way, and an
# orphaned `cargo test` still holding the build lock, which made the next
# run block and then look like it had been killed too.
#
# Detached, the verdict is a file on the machine that produced it, so a
# dropped connection costs nothing and there is never more than one
# runner. `--result` refuses to guess: it reports "still running" rather
# than an empty log, because an empty log and a clean pass look alike.
#
# We export the OrbStack PATH so a runner with OrbStack finds `docker`,
# and we sync .git so `git rev-parse` etc work in biz harness paths.
set -euo pipefail
cd "$(dirname "$0")/.."
# shellcheck source=lib/git-excludes.sh
. scripts/lib/git-excludes.sh

# shellcheck source=lib/testbed.sh
. scripts/lib/testbed.sh
RDIR=$TESTBED_DIR

[[ $# -ge 1 ]] || { echo "usage: $0 [--detach|--result] <gate.sh args...>" >&2; exit 2; }

REMOTE_LOG=/tmp/spg-gate.log
REMOTE_DONE=/tmp/spg-gate.done

# `--prev` reads the log the run before this one left behind.
if [[ "$1" == "--prev" || "$1" == "--result" ]]; then
    testbed_last
    HOST=$TESTBED_HOST
fi

if [[ "$1" == "--prev" ]]; then
    ssh "$HOST" "tail -40 '$REMOTE_LOG.prev' 2>/dev/null || echo 'no previous log'"
    exit $?
fi

if [[ "$1" == "--result" ]]; then
    ssh "$HOST" "
        if [ -f '$REMOTE_DONE' ]; then
            grep -aE 'GATE EXIT|TOTAL |FAILING|gate\.sh .*(PASS|FAIL)' '$REMOTE_LOG' | tail -20
        elif pgrep -qf 'scripts/gate\.sh'; then
            echo 'still running:'
            tail -2 '$REMOTE_LOG' 2>/dev/null
        else
            echo 'NOT RUNNING and no sentinel — the run died. Last lines:'
            tail -5 '$REMOTE_LOG' 2>/dev/null
            exit 1
        fi"
    exit $?
fi

DETACH=""
if [[ "$1" == "--detach" ]]; then
    DETACH=1
    shift
    [[ $# -ge 1 ]] || { echo "usage: $0 --detach <gate.sh args...>" >&2; exit 2; }
fi

testbed_pick macos-arm64 || { echo "no macOS runner was named" >&2; exit 3; }
# the copy is shared with every worktree's pre-commit hook: wait for one
# that holds it rather than move, since --result and --prev read the
# runner picked here. ssh closes every inherited fd above 2, so this shell
# stays alive (no exec) and holds the lock until gate.sh ends; a --detach
# run lets it go once the gate has started
testbed_lock --wait
HOST=$TESTBED_HOST
testbed_sync
# remote-sync never sends .git. The biz / sqllogictest harnesses call
# `git rev-parse`, so the main checkout's .git goes along on its own.
if [ -d .git ]; then
    rsync -azc --delete .git/ "$HOST:$RDIR/.git/"
else
    ssh -n "$HOST" "cd '$RDIR' && { [ -d .git ] || git init -q; }"
fi
mirror_global_excludes "$HOST" "$RDIR" || true

# Stage what just arrived, because the selectors here are diffs.
#
# `affected_selection` and `pins_current` both ask
# `git diff --name-only HEAD`, which lists tracked files — staged or not.
# The remote checkout sits at whatever commit it was last synced from and
# receives everything else over rsync, so a file that is NEW locally
# arrives here UNTRACKED and no diff mentions it.
#
# v7.38.23 found what that costs: a new e2e pin was added, the tier ran,
# and `pins-current` reported "no e2e pins touched — skipped". The step
# whose entire purpose is to run this commit's pins — and to go red when
# a pin file is not wired into `main.rs` — saw nothing, because the pin
# was the one untracked file in the tree. Staged, the same run reports
# "1 pin(s) over 1 touched file(s)".
#
# `git diff ... HEAD` counts staged changes, so this only ever ADDS to
# what the selectors see. Nothing here is committed or pushed.
ssh "$HOST" "cd '$RDIR' && git add -A" 2>/dev/null || true
if [[ -n "$DETACH" ]]; then
    # One runner at a time: a second would fight the first for the cargo
    # build lock and both would look hung.
    ssh "$HOST" "pkill -f 'scripts/gate\\.sh' 2>/dev/null; sleep 1; true"
    ssh "$HOST" "cd '$RDIR' && nohup bash scripts/mini-gate-runner.sh $* > /dev/null 2>&1 &"
    echo "started on $HOST — read it with: scripts/test-on-mini.sh --result"
    exit 0
fi

# OrbStack PATH so `docker` resolves on the non-interactive ssh shell.
# `export` (not just prefix) so child processes — including `cargo run`
# subprocesses spawned by gate.sh — inherit the PATH and can find
# docker. Without `export`, the prefix-set PATH was visible to bash
# but not to its children, making biz dump_compat / data_compat fail
# silently while sqllogictest (which doesn't shell out to docker) passed.
ssh "$HOST" "export PATH=/Applications/OrbStack.app/Contents/MacOS/xbin:\$PATH && cd '$RDIR' && exec scripts/gate.sh $*"
exit $?
