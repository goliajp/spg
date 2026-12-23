# shellcheck shell=bash
# Sourced by the scripts that run a tier on a testbed: which runner, and
# the copy of this tree there.
#
# The runner is not a fixed host. The pick command names the one that can
# start the job now, preferring the machine used last time (`--stay`), so
# a tier keeps coming back to the same tree and target/ and moves only
# while that machine is busy.
#
# What belongs to one site is configuration, never in this repository:
# `KEY=value` lines, taken literally, in `testbed.conf` in the git common
# directory, which every worktree shares, or in the file SPG_TESTBED_CONF
# names. An environment variable of a key's name comes first. Every key
# is needed; without one the caller of testbed_config stops there.
#
#   SPG_TESTBED_PICK    command that prints the runner to use; called with
#                       --platform, --stay and --max-wait added, and fails
#                       when no runner was free in time
#   SPG_TESTBED_SYNC    command that copies this checkout to a runner:
#                       <command> <device> --name <copy> [--also <path>];
#                       it compares content and carries no mtimes
#   SPG_TESTBED_COPY    the copy's name
#   SPG_TESTBED_DIR     its directory there, from the login directory
#   SPG_TESTBED_MARKER  file the sync leaves at the top of the copy
#   SPG_TESTBED_SSH     `<device>=<ssh destination>` words; a device that
#                       is not listed is its own destination
#   SPG_TESTBED_LOCK    path, on a runner, of the command that keeps jobs
#                       and benchmarks apart: `heavy [--max-wait <s>]
#                       --key <key> <command>` runs a job under the lock,
#                       exit 75 when it gave up waiting, and `status`
#                       lists holders and waiters. Scripts that run on a
#                       runner get it from their caller's environment.
#
# SPG_TESTBED=<device> skips the pick and uses that runner.

testbed_config() {
    local file key missing=""
    file=${SPG_TESTBED_CONF:-$(git rev-parse --git-common-dir)/testbed.conf}
    for key in PICK SYNC COPY DIR MARKER SSH LOCK; do
        key=SPG_TESTBED_$key
        [ -n "${!key:-}" ] ||
            printf -v "$key" '%s' "$(sed -n "s/^$key=//p" "$file" 2>/dev/null)"
        [ -n "${!key}" ] || missing="$missing $key"
    done
    [ -z "$missing" ] || {
        echo "${0##*/}: no testbed configuration for$missing (looked in $file and the environment)" >&2
        exit 3
    }
}

# where the last macOS runner is remembered: shared by every worktree
testbed_state() {
    printf '%s/spg-testbed\n' "$(git rev-parse --git-common-dir)"
}

# the ssh destination of a device
testbed_host() {
    local pair
    for pair in $SPG_TESTBED_SSH; do
        if [ "${pair%%=*}" = "$1" ]; then
            printf '%s\n' "${pair#*=}"
            return 0
        fi
    done
    printf '%s\n' "$1"
}

# testbed_pick <platform>: set TESTBED_DEVICE and TESTBED_HOST, or return
# non-zero when no runner was named in time. A macOS pick stays on the
# runner it named last time while that one has room.
testbed_pick() {
    local platform=$1 dev last stay=() pick
    if [ -n "${SPG_TESTBED:-}" ]; then
        dev=$SPG_TESTBED
    else
        if [ "$platform" = macos-arm64 ]; then
            last=$(cat "$(testbed_state)" 2>/dev/null || true)
            [ -z "$last" ] || stay=(--stay "$last")
        fi
        read -ra pick <<<"$SPG_TESTBED_PICK"
        dev=$("${pick[@]}" --platform "$platform" ${stay[@]+"${stay[@]}"} \
            --max-wait "${SPG_TESTBED_MAX_WAIT:-1800}" </dev/null) || return 1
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
    # shellcheck disable=SC2034 # read by the scripts that source this
    TESTBED_HOST=$(testbed_host "$TESTBED_DEVICE")
}

# copy this checkout to the picked runner; extra arguments go to the sync
# command (e.g. --also tmp/docs). Neither this nor the pick reads stdin: a
# hook's stdin can carry the commit message
testbed_sync() {
    local sync
    read -ra sync <<<"$SPG_TESTBED_SYNC"
    "${sync[@]}" "$TESTBED_DEVICE" --name "$SPG_TESTBED_COPY" "$@" </dev/null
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
    file="$(git rev-parse --git-common-dir)/${SPG_TESTBED_COPY}-${TESTBED_DEVICE}.lock"
    exec 9>>"$file"
    if ! perl -MFcntl=:flock -e 'open(my $f, ">&=", 9) or exit 2; flock($f, LOCK_EX | LOCK_NB) or exit 1'; then
        if [ "${1:-}" != --wait ]; then
            exec 9>&-
            echo "${me}: ${TESTBED_DEVICE}:~/${SPG_TESTBED_DIR} is in use from this clone ($(cat "$file"))"
            return 1
        fi
        echo "${me}: ${TESTBED_DEVICE}:~/${SPG_TESTBED_DIR} is in use from this clone ($(cat "$file")); waiting" >&2
        perl -MFcntl=:flock -e 'open(my $f, ">&=", 9) or exit 2; flock($f, LOCK_EX) or exit 1'
    fi
    printf '%s, pid %s, %s, since %s\n' "$me" "$$" "$PWD" "$(date '+%H:%M:%S')" >"$file"
}

testbed_unlock() {
    exec 9>&-
}
