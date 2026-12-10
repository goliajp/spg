# shellcheck shell=bash
# Sourced by the scripts that run a tier on a testbed: which runner, and
# the copy of this tree there.
#
# The runner is not a fixed host. `devops runner pick` names the one
# that can start the job now, preferring the machine used last time
# (`--stay`), so a tier keeps coming back to the same tree and target/
# and moves only while that machine is busy. The copy is always
# ~/work/spg-ci, made by remote-sync, so the runner's cleanup and disk
# budget see it.
#
# SPG_TESTBED=<device> skips the pick and uses that runner.

TESTBED_COPY=spg-ci
TESTBED_DIR=work/spg-ci
TESTBED_SYNC=${SPG_REMOTE_SYNC:-$HOME/workspace/goliajp/golia-claude-configs/bin/remote-sync}

# where the last macOS runner is remembered: shared by every worktree
testbed_state() {
    printf '%s/spg-testbed\n' "$(git rev-parse --git-common-dir)"
}

# the ssh destination of a device
testbed_host() {
    case $1 in
        lx64 | firefly | wx64-debian) printf 'root@%s\n' "$1" ;;
        *) printf '%s\n' "$1" ;;
    esac
}

# testbed_pick <platform>: set TESTBED_DEVICE and TESTBED_HOST, or return
# non-zero when no runner was named in time. A macOS pick stays on the
# runner it named last time while that one has room.
testbed_pick() {
    local platform=$1 dev last stay=()
    if [ -n "${SPG_TESTBED:-}" ]; then
        dev=$SPG_TESTBED
    else
        if [ "$platform" = macos-arm64 ]; then
            last=$(cat "$(testbed_state)" 2>/dev/null || true)
            [ -z "$last" ] || stay=(--stay "$last")
        fi
        dev=$(devops runner pick --kind test --platform "$platform" --repo spg \
            --copy "$TESTBED_COPY" ${stay[@]+"${stay[@]}"} \
            --wait --max-wait "${SPG_TESTBED_MAX_WAIT:-1800}" </dev/null) || return 1
        [ "$platform" != macos-arm64 ] || printf '%s\n' "$dev" > "$(testbed_state)"
    fi
    TESTBED_DEVICE=$dev
    TESTBED_HOST=$(testbed_host "$dev")
}

# the device the last macOS tier went to, for reading its results
testbed_last() {
    TESTBED_DEVICE=${SPG_TESTBED:-$(cat "$(testbed_state)" 2>/dev/null || true)}
    [ -n "$TESTBED_DEVICE" ] || {
        echo "no testbed has been used from this clone yet" >&2
        return 1
    }
    TESTBED_HOST=$(testbed_host "$TESTBED_DEVICE")
}

# copy this checkout to ~/work/spg-ci on the picked runner; extra
# arguments go to remote-sync (e.g. --also tmp/docs). Neither this nor
# the pick reads stdin: a hook's stdin can carry the commit message
testbed_sync() {
    "$TESTBED_SYNC" "$TESTBED_DEVICE" --name "$TESTBED_COPY" "$@" </dev/null
}

# testbed_lock [--wait]: hold the copy on TESTBED_DEVICE for this
# process. Without --wait, say who holds it and return 1 when another
# process does; with --wait, say so and block until it is free. Every
# script and worktree of this clone that syncs into the copy takes it: a
# second hook's sync once replaced the tree under a first hook's build,
# which then compiled older files. The lock is a flock on fd 9, so it goes
# away with its holder and is never stale. ssh closes inherited fds, so the
# holder itself must stay alive (not exec into ssh) while the remote runs.
testbed_lock() {
    local file me=${0##*/}
    file="$(git rev-parse --git-common-dir)/spg-ci-${TESTBED_DEVICE}.lock"
    exec 9>>"$file"
    if ! perl -MFcntl=:flock -e 'open(my $f, ">&=", 9) or exit 2; flock($f, LOCK_EX | LOCK_NB) or exit 1'; then
        if [ "${1:-}" != --wait ]; then
            exec 9>&-
            echo "${me}: ${TESTBED_DEVICE}:~/${TESTBED_DIR} is in use from this clone ($(cat "$file"))"
            return 1
        fi
        echo "${me}: ${TESTBED_DEVICE}:~/${TESTBED_DIR} is in use from this clone ($(cat "$file")); waiting" >&2
        perl -MFcntl=:flock -e 'open(my $f, ">&=", 9) or exit 2; flock($f, LOCK_EX) or exit 1'
    fi
    printf '%s, pid %s, %s, since %s\n' "$me" "$$" "$PWD" "$(date '+%H:%M:%S')" >"$file"
}

testbed_unlock() {
    exec 9>&-
}
