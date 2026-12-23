# shellcheck shell=bash
# Sourced by the scripts that copy this working tree to a testbed and
# compare `git write-tree` on both sides.
#
# Git ignores a path for three reasons: the repository's .gitignore
# files, the clone's .git/info/exclude, and the user's global excludes
# file. A copy made with only the first reason in mind carries paths the
# local tree leaves out, and the far `git add -A` then hashes them into
# its tree: the two trees differ and the witness refuses a copy that is
# otherwise exact. These give both halves the user's global rules too,
# and the far one the file the sync leaves in its copy.

# The user's global excludes file, as git resolves it; empty when there
# is none.
global_excludes_file() {
    local f
    f=$(git config --path --get core.excludesFile 2>/dev/null) ||
        f="${XDG_CONFIG_HOME:-$HOME/.config}/git/ignore"
    [ -f "$f" ] && printf '%s\n' "$f"
    return 0
}

# The rsync argument that leaves out what the global excludes file
# ignores, or nothing. One word at most, so callers can expand it as
# `${x:+"$x"}` (bash 3.2 has no `mapfile`, and an empty array under
# `set -u` is an error there).
global_excludes_rsync_args() {
    local f
    f=$(global_excludes_file)
    [ -n "$f" ] && printf '%s\n' "--exclude-from=$f"
    return 0
}

# Make the clone at HOST:DIR ignore the sync's MARKER file and what the
# global excludes file ignores, through its own .git/info/exclude (never
# tracked).
mirror_excludes() {
    local host=$1 dir=$2 marker=$3 f
    f=$(global_excludes_file)
    { printf '/%s\n' "$marker"; [ -z "$f" ] || cat "$f"; } |
        ssh -o BatchMode=yes "$host" "mkdir -p '$dir/.git/info' && cat > '$dir/.git/info/exclude'"
}
