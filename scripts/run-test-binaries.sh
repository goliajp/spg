#!/usr/bin/env bash
# v7.39.12 — build one cargo selection, then run its harnesses directly.
#
# Every distinct `cargo test` target selection costs a full rebuild,
# because cargo resolves features over the selected members and a
# different member set is a different feature set. Measured on this
# workspace, same command, same tree:
#
#   after a DIFFERENT selection ran   358 s
#   after the SAME selection ran       11 s
#   the fifteen harnesses, by hand     11 s
#
# So the 347 s is cargo re-resolving and rebuilding, not the tests —
# they take ten seconds — and a tier that makes a dozen differently
# shaped cargo calls pays that over and over. This runs ONE selection
# and then executes what it produced.
#
# Usage: run-test-binaries.sh <label> [cargo test selection args...]
#   env: RUN_FILTER=<substring>   only harnesses whose name contains it
#        RUN_SKIP=<substring,...>  harnesses whose name contains one of these
#                                  are not executed
#        RUN_ENV="K=V K2=V2"      extra environment for each harness
#        RUN_ARGS="--ignored"     extra arguments for each harness
#        RUN_JOBS=<n>             harnesses run at once (default 1)
set -uo pipefail
cd "$(dirname "$0")/.."

label="${1:?usage: run-test-binaries.sh <label> [cargo args...]}"
shift

# v7.40.10 — `XXXXXX` in the template, because GNU coreutils requires it.
#
# macOS `mktemp -t foo` invents the suffix; GNU `mktemp -t foo` answers
# `mktemp: too few X's in template 'foo'` and returns an empty path, and
# the script then writes to "" and reports `the build failed` for a
# build that never ran. Measured on a Linux CI runner the first time
# this script was called from there.
list=$(mktemp -t spg-testbins.XXXXXX)
times=$(mktemp -t spg-testtimes.XXXXXX)

# `--no-run` builds; the JSON stream names what it built and where the
# package lives, which is the working directory cargo would have used.
# v7.39.12 — the build's stderr is kept, because "the build failed" with
# the reason discarded is a message nobody can act on. It cost one
# release-gate run to read as an unexplained failure.
build_err=$(mktemp -t spg-testbuild.XXXXXX)
trap 'rm -f "$list" "$times" "$build_err"' EXIT
if ! cargo test -q --locked "$@" --no-run --message-format=json 2>"$build_err" \
    | python3 -c '
import sys, json, os
seen = set()
for line in sys.stdin:
    if not line.startswith("{"):
        continue
    d = json.loads(line)
    exe = d.get("executable")
    if not exe or exe in seen:
        continue
    # Only harnesses. `--tests` also BUILDS the plain binaries an
    # integration test depends on — spg-server, spgctl, pg_isready —
    # and those carry an `executable` too. Running one of those with
    # `--quiet` runs its real `main`: "spg: unknown command: --quiet".
    if not d.get("profile", {}).get("test"):
        continue
    seen.add(exe)
    pkg_dir = os.path.dirname(d.get("manifest_path", ""))
    name = d["target"]["name"]
    # v7.40.11 — the package NAME, which is not always the directory
    # name. Cargo spells a package id as `path+file:///…/<dir>#<version>`
    # when the two agree and `path+file:///…/<dir>#<name>@<version>` when
    # they do not, and this read the last path segment either way. So
    # `spg-sqlx-pgwire`, which lives in `xtests/sqlx-pgwire`, was
    # labelled `sqlx-pgwire::smoke`, and the
    # `RUN_FILTER=spg-sqlx-pgwire` in gate.sh matched nothing. The sqlx
    # binary-protocol leg reported `0/0 harnesses green, 0 tests`,
    # exited 0, and the gate around it passed.
    head, sep, tail = d["package_id"].partition("#")
    if sep and "@" in tail:
        pkg = tail.split("@", 1)[0]
    else:
        pkg = head.rstrip("/").split("/")[-1]
    print(exe + "\t" + pkg_dir + "\t" + pkg + "::" + name)
' > "$list"; then
    echo "$label: the build failed" >&2
    cat "$build_err" >&2
    exit 1
fi

n=$(grep -c . "$list" || true)
[ "$n" -gt 0 ] || { echo "$label: the selection produced no test binaries" >&2; exit 1; }

# 9.2.0 — RUN_JOBS harnesses at a time (default one). The e2e step is a
# sum of harnesses whose own test time is minutes apart, run one after
# another; with several at once the step costs about its slowest harness.
# Largest binary first, so the longest harness starts at once rather
# than last.
results=$(mktemp -d -t spg-testresults.XXXXXX)
trap 'rm -f "$list" "$times" "$build_err"; rm -rf "$results"' EXIT
jobs_max="${RUN_JOBS:-1}"

run_one() {
    local idx=$1 exe=$2 pkg=$3 name=$4 started out rc inner t
    # cargo runs a test binary with the package root as its working
    # directory, and fixtures are opened relative to it.
    started=$(date +%s)
    out=$(cd "$pkg" && env ${RUN_ENV:-} "$exe" --quiet ${RUN_ARGS:-} 2>&1)
    rc=$?
    # v7.39.12 — every harness records its own wall clock.
    #
    # The step-level number and the same work measured by hand have
    # disagreed by 4x, and six hypotheses about the difference were
    # each refuted by measurement. A per-harness row says whether the
    # gap is spread across all of them (the machine) or concentrated in
    # a few (those harnesses), which is the question the step-level
    # number cannot answer.
    #
    # v7.39.13 — and prints it as it goes, so a long step shows where it
    # is. libtest's own figure goes beside the wall clock: `finished in`
    # is the tests, the wall clock is the tests plus building the
    # process, loading it, and whatever it spawns.
    inner=$(printf '%s' "$out" | grep -oE 'finished in [0-9.]+s' | tail -1 | cut -d' ' -f3)
    printf '%6ss wall  %8s in-test  %s\n' \
        "$(( $(date +%s) - started ))" "${inner:-?}" "$name" | tee -a "$times"
    t=$(printf '%s' "$out" | grep -oE '[0-9]+ passed' | head -1 | cut -d' ' -f1)
    printf '%s\t%s\t%s\n' "$rc" "${t:-0}" "$name" > "$results/$idx.rc"
    if [ "$rc" != 0 ]; then
        printf '%s\n' "$out" | tail -40 >&2
    fi
}

selected=0
while IFS=$'\t' read -r exe pkg name || [ -n "${exe:-}" ]; do
    [ -x "$exe" ] || continue
    # RUN_FILTER is a comma-separated list of substrings; a harness runs
    # when its <package>::<target> label contains any of them.
    if [ -n "${RUN_FILTER:-}" ]; then
        keep=0
        IFS=, read -r -a _wanted <<< "$RUN_FILTER"
        for w in "${_wanted[@]}"; do
            case "$name" in *"$w"*) keep=1; break ;; esac
        done
        [ "$keep" = 1 ] || continue
    fi
    # v7.39.13 — and RUN_SKIP is the other direction, for harnesses this
    # profile cannot run. `perf_gate` and `slo_smoke` compile to zero
    # tests under debug, and `gate.sh gates` runs them in release, which
    # is where they mean anything. Executing them here cost 222 s of the
    # e2e step's 1,356 s -- `spg-server::slo_smoke` alone spent 56 s
    # running nothing, because the first execution of a freshly linked
    # binary is assessed by the system whatever is inside it.
    if [ -n "${RUN_SKIP:-}" ]; then
        drop=0
        IFS=, read -r -a _unwanted <<< "$RUN_SKIP"
        for w in "${_unwanted[@]}"; do
            case "$name" in *"$w"*) drop=1; break ;; esac
        done
        [ "$drop" = 0 ] || continue
    fi
    selected=$((selected+1))
    # Polled: macOS ships bash 3.2, which has no `wait -n`.
    while [ "$(jobs -rp | wc -l)" -ge "$jobs_max" ]; do
        sleep 0.2
    done
    run_one "$selected" "$exe" "$pkg" "$name" &
done < <(while IFS=$'\t' read -r exe pkg name; do
    printf '%s\t%s\t%s\t%s\n' "$(wc -c < "$exe" 2>/dev/null || echo 0)" "$exe" "$pkg" "$name"
done < "$list" | sort -t$'\t' -k1,1nr | cut -f2-)
wait

# A harness that left no result did not finish: that is a failure, not a
# row to leave out of the count.
finished=$(find "$results" -name '*.rc' | wc -l | tr -d ' ')
if [ "$finished" -ne "$selected" ]; then
    echo "$label: $selected harness(es) started, $finished reported a result" >&2
    exit 1
fi

pass=0; fail=0; tests=0; failed_names=""
for f in "$results"/*.rc; do
    [ -e "$f" ] || continue
    IFS=$'\t' read -r rc t name < "$f"
    tests=$(( tests + t ))
    if [ "$rc" = 0 ]; then
        pass=$(( pass + 1 ))
    else
        fail=$(( fail + 1 ))
        failed_names="$failed_names $name"
    fi
done

# v7.40.11 — a filter that matches nothing is an instrument failure, not
# a clean run. `gate.sh` asked for `RUN_FILTER=spg-sqlx-pgwire`, the
# label carried the directory name instead of the package name, no
# harness matched, and this printed `0/0 harnesses green, 0 tests` and
# exited 0 — so the sqlx binary-protocol gate had been running no tests
# at all while the step around it reported PASS. The name fix is above;
# this is the assertion that makes the next such mismatch red.
if [ -n "${RUN_FILTER:-}" ] && [ "$selected" -eq 0 ]; then
    echo "$label: RUN_FILTER='$RUN_FILTER' matched none of the $n harness(es) built." >&2
    echo "$label: what was built:" >&2
    cut -f3 "$list" | sed 's/^/    /' >&2
    exit 1
fi

echo "$label: $pass/$((pass+fail)) harnesses green, $tests tests"
# The five slowest, so a step's cost is attributable from its own log.
slow=$(sort -rn "$times" | head -5 | tr '\n' ';' | sed 's/;$//')
echo "$label: slowest —$slow"
[ "$fail" = 0 ] || { echo "$label: FAILED —$failed_names" >&2; exit 1; }
