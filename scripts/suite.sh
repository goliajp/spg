#!/usr/bin/env bash
# suite.sh — v7.38 tier entry (design D1: this shell stays THIN).
#
#   scripts/suite.sh precommit
#   scripts/suite.sh prerelease [--on-mini]     (S1.4 wires --on-mini)
#   scripts/suite.sh full
#
# All orchestration lives in `suite-run` (xtests/suitelib); this file
# only checks the environment the tier is entitled to and forwards.
set -euo pipefail
cd "$(dirname "$0")/.."

# S1.4 — `--result` reads the detached mini run's verdict; refuses to
# guess while it is still running (test-on-mini.sh discipline).
#
# v7.38.13 — the liveness probe used to look for "scripts/suite.sh",
# which `--on-mini` never launches: it launches
# `bash scripts/mini-suite-runner.sh`. So EVERY in-progress run was
# reported as "the run died", exit 1. That is the worst direction for
# this particular lie to point -- it invites killing a healthy run and
# starting it over. Caught during the 7.38.13 release, on a run whose
# clippy was visibly still going.
# The testbed is a macOS runner picked per run (scripts/lib/testbed.sh);
# `--result` reads the one the last `--on-mini` went to.
# shellcheck source=lib/testbed.sh
. scripts/lib/testbed.sh
RDIR=$TESTBED_DIR

# 8.0.1 — bring the evidence back to the machine that will be asked for it.
#
# `prerelease` and `full` run on the TESTBED, so their reports are
# written there. `release.sh`'s preflight asks `prerelease-verdict.sh`
# for a green prerelease report on HEAD, and that script reads the LOCAL
# `target/suite/`. So the sanctioned way to run the battery put the
# evidence in the one place the gate cannot see it.
#
# What that cost, on the v8.0.0 train: the preflight found no report,
# fell back to running `gate.sh all` here, and its perf step answered
# "PG_URI and SPG_URI are unset, so nothing was compared" — because that
# step configures both legs itself only when it detects the testbed.
# The release was blocked by a gate that cannot pass on this machine
# while the testbed's own green report for the same SHA sat unread. It
# was copied by hand. A step that needs someone to remember is the next
# step that gets forgotten.
#
# Reports are named `report-<tier>-<runid>.json` and the runid ends in
# HEAD's 7-character short SHA, which is exactly what the verdict script
# matches on — so fetching by that SHA cannot bring back evidence for
# another tree.
fetch_reports() {
    local sha rc
    sha=$(git rev-parse --short=7 HEAD 2>/dev/null) || return 0
    mkdir -p target/suite
    set +e
    scp -q "${HOST}:${RDIR}/target/suite/report-"*"-${sha}.json" target/suite/ 2>/dev/null
    rc=$?
    set -e
    if [[ $rc -eq 0 ]]; then
        local n
        n=$(ls -1 target/suite/report-*-"${sha}".json 2>/dev/null | wc -l | tr -d " ")
        echo "suite: fetched ${n} report(s) for ${sha} from ${HOST} into target/suite/"
    else
        echo "suite: no report for ${sha} on ${HOST} — nothing fetched"
    fi
}

if [[ "${1:-}" == "--result" ]]; then
    testbed_last
    HOST=$TESTBED_HOST
    set +e
    out=$(ssh "$HOST" '
        if [ -f /tmp/spg-suite.done ]; then
            tail -20 /tmp/spg-suite.log
        elif pgrep -qf "mini-suite-runner\.sh|suite-run (precommit|prerelease|full)"; then
            echo "still running:"; tail -3 /tmp/spg-suite.log
        else
            echo "NOT RUNNING and no sentinel — the run died. Last lines:"
            tail -5 /tmp/spg-suite.log; exit 1
        fi')
    rc=$?
    set -e
    printf "%s\n" "$out"
    # Only when the run has finished: a report copied mid-run describes
    # a tier that has not reached its own verdict.
    if [[ $rc -eq 0 ]] && ! printf "%s" "$out" | grep -q "^still running:"; then
        fetch_reports
    fi
    exit $rc
fi

TIER="${1:-}"
case "$TIER" in
    precommit|prerelease|full) ;;
    *) echo "usage: $0 <precommit|prerelease|full> [--on-mini] | --result" >&2; exit 2 ;;
esac
shift

# S1.4 — run this tier on the testbed: rsync (P-protecting target/,
# r1022), launch detached via the runner file, come back for the
# verdict with `suite.sh --result`.
if [[ "${1:-}" == "--on-mini" ]]; then
    # v7.38.14 — `rsync -a` preserves mtimes, and cargo decides what to
    # rebuild from mtimes. A source file edited at 00:14 and synced at
    # 00:27 lands on the testbed looking OLDER than the artifact built
    # there at 00:20, so cargo skips it and the run tests the PREVIOUS
    # binary while reporting the current commit.
    #
    # It happened on this very release: a fixture pinned an error message
    # the fix had already removed, and the run failed with the old wording
    # while the source on the testbed plainly contained the new one. The
    # failure is the worst kind -- a green run would have been just as
    # wrong and nobody would have looked.
    #
    # Touching only what rsync actually TRANSFERRED, rather than every
    # source file: a blanket touch forces a full workspace rebuild on
    # every run, which is a real cost paid to fix a rare-looking bug. The
    # transferred list is what cargo needs and nothing more.
    # v7.39.11 — carry the recorded-delta register, which is internal
    # and therefore gitignored, and which the suite's own
    # `recorded_delta_register` row reads. Without it that row skips on
    # the testbed, so the gate would run everywhere except where it is
    # meant to run.
    # v7.39.12 — `-c`, so "changed" means the CONTENT changed.
    #
    # rsync's default is size-and-mtime, and a local `git stash`, a
    # `git checkout`, or a `cargo fmt` pass rewrites mtimes on files
    # whose bytes are identical. Those files transfer, the `touch`
    # below then tells cargo they are new, and cargo rebuilds them —
    # so the tier paid a COLD build of the whole workspace three times
    # over (clippy-driver, debug, release) on a commit that changed one
    # file.
    #
    # Measured on this working tree, same filters, dry run:
    #
    #   by size and mtime   1,618 source files
    #   by content              1 source file
    #
    # That is where the tier's time went. Hashing 1,600 small files on
    # both sides costs seconds; rebuilding the workspace three times
    # costs most of an hour.
    # remote-sync compares content and does not carry mtimes, so a file
    # that changed arrives newer than anything built from it there.
    testbed_pick macos-arm64 || {
        echo "suite: no macOS runner was named" >&2
        exit 3
    }
    # the copy is shared with every worktree's pre-commit hook, and the
    # pkills below would end a hook's tier: wait for it rather than move,
    # since --result reads the runner picked here. The lock covers the
    # sync and the start only; target/suite/.running, which the hook
    # checks, exists once suite-run is built, so a hook arriving while
    # the detached tier still compiles can sync over it
    testbed_lock --wait
    HOST=$TESTBED_HOST
    also=()
    [ ! -d tmp/docs ] || also=(--also tmp/docs)
    testbed_sync ${also[@]+"${also[@]}"}
    # remote-sync never sends .git; the witness below needs a repository
    ssh -n "$HOST" "cd '$RDIR' && { [ -d .git ] || git init -q; }"
    # shellcheck source=lib/git-excludes.sh
    . scripts/lib/git-excludes.sh
    # v7.40.12 — witness the bytes, the way `precommit-tier.sh` has since
    # r1035. Without it a compile failure on the testbed has two possible
    # causes and no way to tell them apart, and this cost three full-tier
    # runs: the same
    #
    #   error[E0599]: no variant ... named `SessionAuthorization`
    #
    # three times, against a file where `grep -c SessionAuthorization`
    # on the testbed answered 2 both times it was checked, and which
    # compiled by hand there in 51 s. What the runs actually had in
    # common was that NO `libspg_sql-*.rlib` was written on the testbed
    # between Sep 6 19:23 and the hand-run — the failing runs never
    # rebuilt that crate and linked a two-day-old artifact.
    #
    # The mechanism is not pinned down. The witness does not fix it; it
    # tells the next reader, in one line, which half to look at: trees
    # equal means the sources are right and the artifacts are not.
    #
    # The local side is computed in a THROWAWAY index: `git write-tree`
    # reads the index, not the worktree, and a tier is routinely launched
    # with unstaged edits. Staging them to make the trees agree would
    # mutate the user's index as a side effect of running a test.
    # `mktemp -u`, not `mktemp`: git refuses an index file that exists
    # and is empty ("index file smaller than expected").
    local_tree=$(
        _idx=$(mktemp -u) && export GIT_INDEX_FILE="$_idx" &&
            git add -A && git write-tree
        _rc=$?
        rm -f "$_idx"
        exit $_rc
    )
    mirror_global_excludes "$HOST" "$RDIR" || true
    remote_tree=$(ssh -n "$HOST" "cd '$RDIR' && git read-tree --empty && git add -A && git write-tree" 2>/dev/null) || remote_tree=""
    if [ "$local_tree" != "$remote_tree" ]; then
        echo "suite: ${HOST}'s tree is ${remote_tree:-unreadable}, this run is ${local_tree}" >&2
        echo "suite: it would be grading something else — refusing to start" >&2
        exit 3
    fi
    echo "suite: ${HOST} tree ${local_tree} — the same bytes as here"
    # v7.38.14 — kill the RUNNER, not only the suite it wrapped.
    #
    # This killed the inner `scripts/suite.sh` and left
    # `mini-suite-runner.sh` alive. The orphaned runner then carried on to
    # its last two lines -- append "SUITE EXIT" and `touch` the done
    # sentinel -- while the NEW run was already writing the same log. So a
    # freshly started run inherited a completion signal from the corpse of
    # the one before it, and anything waiting on that sentinel read the new
    # run as finished within seconds. Measured: a wait fired on a sentinel
    # stamped 00:33:41 while the log it claimed to describe was still
    # growing at 00:35:11.
    #
    # An instrument that says "done" about a run still in progress is the
    # same failure as one that says "dead" about a run still alive, which
    # this file also had until this release.
    # 8.0.2 — and the processes those two SPAWNED.
    #
    # The two pkills above end the shell scripts. They do not end
    # `suite-run`, which is the binary that does the work, and they do
    # not end the servers IT started. Measured on 2026-09-16, three
    # tier runs started within fifteen minutes of each other:
    #
    #   3d944c1  p:e2e p:gates f:biz
    #   c94c7aa  f:e2e f:gates f:biz
    #   2aee123  f:e2e f:gates f:biz
    #   e1488a8  f:e2e f:gates f:biz
    #
    # against `p:e2e p:gates p:biz` on the run before them. The failures
    # were `Connection reset by peer`, `expected to read 5 bytes, got 0
    # bytes at EOF` and `pool timed out while waiting for an open
    # connection` -- the signature of a box with another tier still on
    # it, not of a defect in the tree. Killing the leftovers by hand and
    # running once more passed all three steps on the same commit.
    #
    # Four `spg-server` processes were still up after the pkills, all of
    # them sweep legs under `/tmp/spg-tests/`, one of them nineteen
    # minutes old. They are spawned with a RELATIVE argv[0]
    # (`./target/release/spg-server`), so a pattern written against the
    # checkout path does not match them; the data directory is what
    # identifies them, and `/tmp/spg-tests/` is this suite's own scratch
    # root and nothing else's.
    #
    # Then CHECK, because a cleanup that silently leaves something
    # behind is the failure it was written to stop. A contaminated box
    # is refused rather than measured: the run that would follow cannot
    # tell a slow step from somebody else's load, and today it spent
    # three runs proving that.
    ssh "$HOST" "pkill -f 'mini-suite-runner\\.sh' 2>/dev/null; \
                 pkill -f 'scripts/suite\\.sh' 2>/dev/null; \
                 pkill -f 'target/[a-z]*/suite-run' 2>/dev/null; sleep 2; \
                 pkill -f 'spg-server .*/tmp/spg-tests/' 2>/dev/null; sleep 2; \
                 rm -f /tmp/spg-suite.done; true"
    # The pattern is ANCHORED at the start of the command, and both
    # halves of that matter.
    #
    # `[s]uite-run` only stops grep from finding ITSELF. It does not
    # stop `ps` from showing the SHELL ssh runs this in, whose own argv
    # carries the pattern text -- so the unanchored form counted 2 with
    # one planted process on the box, and would have counted 1 on a
    # clean one. A guard that can never read zero refuses every run,
    # which is the same defect as one that can never read more.
    #
    # Anchoring fixes it because that shell's command begins `zsh -c`
    # while a leg's begins with its own path. Measured both ways: one
    # planted process reads 1, and reads 0 once it is gone.
    #
    # `; true` because `grep -c` exits 1 when the count is 0 and the
    # count is still on stdout -- an `|| echo 0` here would append a
    # SECOND line, and the comparison below would be reading "0\n0".
    leftover=$(ssh -n "$HOST" "ps -ax -o command= | grep -c '^[^ ]*suite-run \|^[^ ]*spg-server .*/tmp/spg-tests/'; true" 2>/dev/null)
    leftover=${leftover:-0}
    if [[ "$leftover" -gt 0 ]]; then
        echo "suite.sh: $HOST still carries $leftover process(es) from an earlier run" >&2
        ssh -n "$HOST" "ps -ax -o pid,etime,command | grep '[s]uite-run \|[s]pg-server .*/tmp/spg-tests/'; true" >&2 || true
        echo "suite.sh: refusing to start — a tier measured beside another one reports its \
neighbour's contention as this tree's failure. End them and run again." >&2
        exit 2
    fi
    ssh "$HOST" "cd '$RDIR' && nohup bash scripts/mini-suite-runner.sh $TIER > /dev/null 2>&1 &"
    echo "suite $TIER started on $HOST — read it with: scripts/suite.sh --result"
    exit 0
fi

# Tier entitlements (audit A12): precommit must run anywhere — no
# docker, no network beyond localhost. Say so before a step fails
# confusingly halfway in.
if [[ "$TIER" != "precommit" ]]; then
    command -v docker >/dev/null 2>&1 || {
        echo "suite.sh: $TIER needs docker (live-PG legs) and it is not on PATH" >&2
        exit 2
    }
fi

# v7.39.13 — keep the run's output.
#
# `run-test-binaries.sh` ends every step with its five slowest
# harnesses, precisely so a step's cost is attributable from its own
# log. A prerelease `e2e` step ran 3,911 s, printed that line, and sent
# it to a terminal and nowhere else — so the only way left to ask what
# it had spent the hour on was to run the hour again. The report JSON
# holds durations; it holds nothing about what happened inside one.
#
# `set -euo pipefail` is on, so cargo's exit status still decides.
mkdir -p target/suite
SUITE_LOG="target/suite/log-${TIER}-$(date -u +%Y%m%d%H%M%S).txt"
echo "suite: $TIER — output also kept in $SUITE_LOG"
cargo run -q -p suitelib --bin suite-run -- "$TIER" "$@" 2>&1 | tee "$SUITE_LOG"
