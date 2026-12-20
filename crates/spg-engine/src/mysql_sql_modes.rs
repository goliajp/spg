//! The names of `sql_mode`, and the two that stand for a list of others.

use alloc::string::String;
use alloc::vec::Vec;

/// MySQL's `sql_mode` names, in the order it prints them.
const SQL_MODES: [&str; 21] = [
    "REAL_AS_FLOAT",
    "PIPES_AS_CONCAT",
    "ANSI_QUOTES",
    "IGNORE_SPACE",
    "ONLY_FULL_GROUP_BY",
    "NO_UNSIGNED_SUBTRACTION",
    "NO_DIR_IN_CREATE",
    "ANSI",
    "NO_AUTO_VALUE_ON_ZERO",
    "NO_BACKSLASH_ESCAPES",
    "STRICT_TRANS_TABLES",
    "STRICT_ALL_TABLES",
    "NO_ZERO_IN_DATE",
    "NO_ZERO_DATE",
    "ALLOW_INVALID_DATES",
    "ERROR_FOR_DIVISION_BY_ZERO",
    "TRADITIONAL",
    "HIGH_NOT_PRECEDENCE",
    "NO_ENGINE_SUBSTITUTION",
    "PAD_CHAR_TO_FULL_LENGTH",
    "TIME_TRUNCATE_FRACTIONAL",
];

/// The modes `ANSI` and `TRADITIONAL` stand for, themselves among them.
const COMBINED: [(&str, &[&str]); 2] = [
    (
        "ANSI",
        &[
            "REAL_AS_FLOAT",
            "PIPES_AS_CONCAT",
            "ANSI_QUOTES",
            "IGNORE_SPACE",
            "ONLY_FULL_GROUP_BY",
            "ANSI",
        ],
    ),
    (
        "TRADITIONAL",
        &[
            "STRICT_TRANS_TABLES",
            "STRICT_ALL_TABLES",
            "NO_ZERO_IN_DATE",
            "NO_ZERO_DATE",
            "ERROR_FOR_DIVISION_BY_ZERO",
            "TRADITIONAL",
            "NO_ENGINE_SUBSTITUTION",
        ],
    ),
];

/// The `sql_mode` list `set` with the modes its `ANSI` or `TRADITIONAL`
/// stand for, as MySQL then prints it; any other list as written. A release
/// before 9.2.0 took the two names for no mode, and what it logged ran so.
pub(crate) fn sql_mode_list(set: String) -> String {
    let written: Vec<&str> = set.split(',').map(str::trim).collect();
    let has = |name: &str| written.iter().any(|w| w.eq_ignore_ascii_case(name));
    let mut combined = COMBINED.iter().filter(|(name, _)| has(name)).peekable();
    if combined.peek().is_none() || crate::replay_mode::older_release() {
        return set;
    }
    let meant: Vec<&str> = combined.flat_map(|(_, modes)| *modes).copied().collect();
    let known = SQL_MODES.iter().filter(|m| meant.contains(*m) || has(m));
    let other = (written.iter())
        .filter(|w| !w.is_empty() && !SQL_MODES.iter().any(|m| m.eq_ignore_ascii_case(w)));
    let all: Vec<&str> = known.chain(other).copied().collect();
    all.join(",")
}
