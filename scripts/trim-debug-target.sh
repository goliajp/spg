#!/usr/bin/env bash
# trim-debug-target.sh <copy> [limit-kb] — on a runner, under its job
# lock: empty <copy>/target/debug once it is over the limit (25 GiB).
#
# Every distinct cargo selection leaves its own full set of test binaries
# there and cargo never removes one, so the copy the pre-commit hook
# builds in only grows; one reached 45 GB.
#
# <copy> has to be the tree this script is in, with cargo's target
# directory inside it: anything else is refused (exit 2). A copy some
# other job is using is left as it is (exit 0), because `cargo clean`
# would take the binaries from under it.
#
# After a clean it builds again what the pre-commit tier's timed steps
# expect to find: `clippy-changed` and `slt-smoke` compile inside their
# own budgets, and from an empty directory each is over its limit and
# fails a good commit. The other steps need nothing from here: the tier
# builds the test binaries of `unit-changed` and `pins-current` before its
# timers start, `fmt` compiles nothing, and `ironrule-smoke` runs the
# release server, which the clean leaves alone. A build that fails here
# fails the commit with its own output.
set -euo pipefail

copy=$(cd "${1:?usage: $0 <copy> [limit-kb]}" && pwd -P)
limit=${2:-$((25 * 1024 * 1024))}
debug=$copy/target/debug
lock=${SPG_TESTBED_LOCK:?not set; the caller passes the path of the lock command}

refuse() { echo "trim: $*" >&2; exit 2; }
leave() { echo "trim: $*; target/debug left as it is"; exit 0; }

# there from the clean until both builds are through: a commit whose own
# error stops them leaves the rest of the work to the next one
owed=$copy/target/.debug-rebuild-owed

# the two selections are the steps' own: cargo keeps separate artefacts
# per selection, and any other would leave them cold
rebuild() {
    [ -e "$owed" ] || return 0
    cd "$copy"
    local from=$SECONDS mid
    cargo clippy -q --workspace --all-targets --locked -- -D warnings
    mid=$SECONDS
    cargo build -q --workspace --exclude spg-bench-competitor --locked --bin sqllogictest
    unlink "$owed"
    echo "trim: rebuilt for the timed steps: clippy $((mid - from)) s, sqllogictest $((SECONDS - mid)) s"
}

[ "$copy/scripts/${0##*/}" -ef "$0" ] || refuse "$copy is not the tree of $0"
for d in "$copy/target" "$debug"; do
    [ ! -L "$d" ] || refuse "$d is a symlink"
done
[ -d "$debug" ] || { rebuild; exit 0; }

# a detached tier names itself here while it waits for the lock and runs
owner=$(sed -n 's/^pid //p' "$copy/target/suite/.running/owner" 2>/dev/null || true)
if [ -n "$owner" ] && kill -0 "$owner" 2>/dev/null; then
    leave "a tier is using $copy (pid $owner)"
fi

# heavy jobs share the lock, and a tier has no marker while suite-run is
# still being built: look for another entry of the lock with this
# directory. A command can span lines; the pid is on an entry's first
# line and the directory at the end of its last.
ancestors=" "
p=$$
while [ "$p" -gt 1 ]; do
    ancestors="$ancestors$p "
    p=$(ps -o ppid= -p "$p" | tr -d ' ')
done
entries=$("$lock" status | awk -F '\t' '
    /^[0-9]+\t(heavy|bench|gui|hold)\t/ { pid = $1 }
    pid && match($NF, /(^| )cwd=/) { print pid, substr($NF, RSTART + RLENGTH); pid = "" }')
held=""
while read -r pid dir; do
    [ "$dir" -ef "$copy" ] || continue
    case $ancestors in
        *" $pid "*) held=1 ;;
        *) leave "another job is using $copy (lock pid $pid)" ;;
    esac
done <<<"$entries"
# without its own entry the list above proves nothing about the others
[ -n "$held" ] || leave "the lock does not list this job in $copy"

size=$(du -sk "$debug" | cut -f1)
[ "$size" -gt "$limit" ] || { rebuild; exit 0; }

cd "$copy"
# where cargo would clean: the environment or a config file can move it
dirs=$(cargo metadata --no-deps --format-version 1 |
    grep -oE '"(target|build)_directory":"[^"]*"' | cut -d'"' -f4 | sort -u)
[ "$dirs" = "$copy/target" ] || refuse "cargo's target directory is not $copy/target: $dirs"

echo "trim: target/debug is $size KB, over $limit KB; cargo clean --profile dev"
touch "$owed"
cargo clean -q --profile dev
rebuild
