#!/usr/bin/env bash
# precommit-tier.sh — run the precommit tier where the machine is idle,
# and prove it graded THIS commit.
#
# The pre-commit hook used to be `exec scripts/suite.sh precommit`, run
# wherever the operator happened to be typing. On the development box
# under its usual load that tier has taken over six minutes and been
# measured at 3,136 s for a step the testbed does in 6.8 s; the same
# tier on the testbed finishes in 45 s. What a gate that slow actually
# produces is `--no-verify`: two commits on 2026-09-05 alone, each
# bypassing the gate and then running it by hand on the testbed anyway.
# A gate people route around is not a gate.
#
# So this runs it on the testbed when there is one, and the interesting
# part is not the offload — it is the WITNESS.
#
# Running a gate on a synced copy is the defect class this repository
# has been bitten by twice: `rsync -a` preserved mtimes and cargo
# graded a stale binary (v7.40.0's MySQL corpus), and rsync'd files are
# untracked on the far side so diff-selected steps could not see them
# (7.38.x). A copy that is nearly right grades green and says nothing.
#
# The witness is `git write-tree`. Locally it hashes the INDEX — which
# during a pre-commit hook is exactly the tree about to be committed.
# What is sent is an export of that index (`git checkout-index`), not
# the worktree, so a partial commit or an untracked file no longer makes
# the two trees differ; on the testbed, after `git add -A` over a fresh
# index, `write-tree` hashes what arrived. Equal object ids mean the
# testbed grades the bytes being committed.
#
# The copy compares content, not size and mtime, and does not carry
# mtimes: a file that changed arrives with a new one, so cargo rebuilds
# it; one that did not is left alone, so cargo does not.
#
# The files the commit changes are computed here, from the index, and
# passed as SPG_CHANGED_FILES: a testbed's own HEAD is wherever it was
# last left and says nothing about this commit.
#
# The testbed is a macOS runner the site's pick command names, staying on
# the one used last time while it has room; a Linux runner when no macOS
# one can take it. scripts/lib/testbed.sh lists the configuration this
# needs; without it nothing starts and the commit is refused.
#
# The layout is checked first, here, on that same export: `cargo fmt`
# builds nothing, and a layout that is off refuses the commit before a
# runner is picked. The tier keeps its own fmt step, which also measures
# how fast the runner is.
#
# The tier itself never runs on the machine that commits: tests do not
# run on the development box. When no runner can take the commit, the
# hook asks again until SPG_PRECOMMIT_MAX_WAIT runs out and then refuses
# the commit.
#
# Env:
#   SPG_TESTBED=<device>    try this runner first; a pick follows when it is busy
#   SPG_TESTBED_MAX_WAIT    seconds each pick waits for a runner (default 300)
#   SPG_PRECOMMIT_RUNNER_WAIT  seconds a runner's job lock may hold the
#                           tier back before the next runner is tried (default 300)
#   SPG_PRECOMMIT_MAX_WAIT  seconds before the commit is refused (default 3600)
set -euo pipefail
cd "$(dirname "$0")/.."
# shellcheck source=lib/testbed.sh
. scripts/lib/testbed.sh
testbed_config

# `ssh -n` everywhere. A hook must not consume the caller's stdin, and
# ssh reads it by default: `git commit -F -` takes its message from
# stdin, so the first version of this file ate the message and the
# commit vanished with no output at all. Nothing here needs stdin.

local_tree=$(git write-tree)
changed=$(git diff --cached --name-only HEAD)

stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT
git checkout-index -a --prefix="$stage/"
(cd "$stage" && cargo fmt --all -- --check </dev/null) || {
    echo "precommit: cargo fmt --check failed on the staged files; the commit is refused before a runner is picked" >&2
    exit 1
}
# Ignored, and read by one check; the tier skips that check without it.
if [ -d tmp/docs ]; then
    mkdir -p "$stage/tmp" && cp -R tmp/docs "$stage/tmp/"
fi

# Grade on a runner of PLATFORM, or return 1 when that is not possible.
try_testbed() {
    testbed_pick "$1" || {
        echo "precommit: no $1 runner was named"
        return 1
    }
    case " $gave_up " in
        *" $TESTBED_DEVICE "*)
            echo "precommit: ${TESTBED_DEVICE} already kept the tier waiting in this pass"
            return 1
            ;;
    esac
    # held from before the sync until the tier's status is back: the
    # `.running` check below starts only after the build, so it cannot
    # keep another worktree's hook from syncing over this one's build
    testbed_lock || return 1
    local rc=0
    grade_on_testbed || rc=$?
    testbed_unlock
    return $rc
}

grade_on_testbed() {
    local host=$TESTBED_HOST path=$SPG_TESTBED_DIR
    ssh -n -o BatchMode=yes -o ConnectTimeout=4 "$host" true 2>/dev/null || {
        echo "precommit: ${host} not reachable"
        return 1
    }
    # v7.40.12 — never sync over a tier already running there: this
    # rsync `--delete`s into its directory, and a `full` run once failed
    # to compile against half-swapped crates. The witness is the run
    # lock's owner pid, so a stale lock left by a killed run does not
    # count.
    if ssh -n "$host" "cd ${path} 2>/dev/null || exit 1
        [ -d target/suite/.running ] || exit 1
        p=\$(sed -n 's/^pid //p' target/suite/.running/owner 2>/dev/null)
        [ -n \"\$p\" ] || exit 1
        kill -0 \"\$p\" 2>/dev/null" 2>/dev/null; then
        echo "precommit: ${host} is running a tier of its own"
        return 1
    fi
    # the sync makes and registers the copy; the second pass below
    # then makes it exactly the index being committed
    testbed_sync >&2 || {
        echo "precommit: the sync to ${TESTBED_DEVICE} failed"
        return 1
    }
    ssh -n "$host" "cd ${path} && { [ -d .git ] || git init -q; } && mkdir -p .git/info \
        && printf '/%s\n' '${SPG_TESTBED_MARKER}' > .git/info/exclude" || return 1
    rsync -rlpcz --delete --filter='P /target/' --filter='P /.git/' \
        --filter="P /${SPG_TESTBED_MARKER}" "$stage/" "${host}:${path}/" || {
        echo "precommit: rsync to ${host} failed"
        return 1
    }
    # A fresh index, so the tree is a pure function of what arrived.
    # `git read-tree --empty` rather than `git rm -r --cached .`, which
    # refuses entries whose index, worktree and HEAD disagree.
    local remote_tree
    remote_tree=$(ssh -n "$host" "cd ${path} && git read-tree --empty && git add -A && git write-tree") || {
        echo "precommit: could not read ${host}'s tree"
        return 1
    }
    if [[ "$local_tree" != "$remote_tree" ]]; then
        echo "precommit: ${host}'s tree is ${remote_tree}, this commit is ${local_tree}"
        return 1
    fi
    echo "precommit: on ${host}, tree ${local_tree} — the same bytes this commit carries"
    # under the machine's job lock: a benchmark measuring there is not
    # disturbed. The release server is rebuilt first: ironrule-smoke runs
    # it, and a binary left by an earlier copy would grade other code.
    # Before it, a target/debug that has outgrown its limit is emptied and
    # what the tier's timed steps need from it is built again, untimed.
    # The wait for that lock is bounded: on a loaded runner it held a new
    # heavy job back until the load dropped, once for over 80 minutes.
    # The lock command exits 75 when it gives up; the tier's own 75 is folded
    # into 1 so that status means only "never started".
    local rc=0
    ssh -n "$host" "cd ${path} && export PATH=\$HOME/.orbstack/bin:\$PATH \
        && { [ ! -f \$HOME/.cargo/env ] || . \$HOME/.cargo/env; } \
        && export SPG_CHANGED_FILES=$(printf '%q' "$changed") SPG_TESTBED_LOCK='${SPG_TESTBED_LOCK}' \
        && \"\$SPG_TESTBED_LOCK\" heavy --max-wait ${runner_wait} --key spg:suite:precommit bash -c \
            'bash scripts/trim-debug-target.sh . && cargo build -q --release -p spg-server && bash scripts/suite.sh precommit; rc=\$?; [ \$rc -ne 75 ] || rc=1; exit \$rc'" ||
        rc=$?
    if [ "$rc" -eq 75 ]; then
        echo "precommit: ${TESTBED_DEVICE} did not let the tier start within ${runner_wait} s; trying another runner"
        gave_up="$gave_up $TESTBED_DEVICE"
        return 1
    fi
    exit $rc
}

# Each pass: the named runner, then a pick that waits at most
# SPG_TESTBED_MAX_WAIT for macOS, then one for Linux; a runner whose copy
# another worktree's hook holds is passed over, and so is one whose
# job lock kept the tier waiting SPG_PRECOMMIT_RUNNER_WAIT earlier in
# the same pass. try_testbed exits with the tier's status once a runner
# grades the commit.
export SPG_TESTBED_MAX_WAIT=${SPG_TESTBED_MAX_WAIT:-300}
runner_wait=${SPG_PRECOMMIT_RUNNER_WAIT:-300}
pinned=${SPG_TESTBED:-}
deadline=$((SECONDS + ${SPG_PRECOMMIT_MAX_WAIT:-3600}))
while :; do
    gave_up=""
    if [ -n "$pinned" ]; then
        SPG_TESTBED=$pinned try_testbed "$pinned" || true
    fi
    SPG_TESTBED='' try_testbed macos-arm64 || SPG_TESTBED='' try_testbed linux-x86_64 || true
    ((SECONDS < deadline)) || break
    echo "precommit: no runner could grade this commit, asking again in 60 s"
    sleep 60
done
echo "precommit: no runner graded this commit within ${SPG_PRECOMMIT_MAX_WAIT:-3600} s;" \
    "the commit is refused (the tier does not run on this machine)" >&2
exit 1
