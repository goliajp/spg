//! The attributes `CREATE AGGREGATE` accepts.

/// The attributes `CREATE AGGREGATE` knows; others are warned about, as on PG.
pub(super) const KNOWN: [&str; 23] = [
    "sfunc",
    "sfunc1",
    "stype",
    "stype1",
    "initcond",
    "initcond1",
    "finalfunc",
    "finalfunc_extra",
    "finalfunc_modify",
    "combinefunc",
    "serialfunc",
    "deserialfunc",
    "msfunc",
    "minvfunc",
    "mstype",
    "msspace",
    "mfinalfunc",
    "mfinalfunc_extra",
    "mfinalfunc_modify",
    "minitcond",
    "sortop",
    "parallel",
    "sspace",
];
