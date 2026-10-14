// CODEGEN: PostgreSQL 18.6's pg_proc rows for its selectivity estimators
//! The restriction and join selectivity estimators PostgreSQL 18.6 ships,
//! which `CREATE` and `ALTER OPERATOR` name as `RESTRICT` and `JOIN`.

/// `(oid, proname, prokind, pronargs, prorettype)`.
pub(crate) const FUNCS: &[(i64, &str, &str, i32, i64)] = &[
    (101, "eqsel", "f", 4, 701),
    (102, "neqsel", "f", 4, 701),
    (103, "scalarltsel", "f", 4, 701),
    (104, "scalargtsel", "f", 4, 701),
    (105, "eqjoinsel", "f", 5, 701),
    (106, "neqjoinsel", "f", 5, 701),
    (107, "scalarltjoinsel", "f", 5, 701),
    (108, "scalargtjoinsel", "f", 5, 701),
    (139, "areasel", "f", 4, 701),
    (140, "areajoinsel", "f", 5, 701),
    (336, "scalarlesel", "f", 4, 701),
    (337, "scalargesel", "f", 4, 701),
    (386, "scalarlejoinsel", "f", 5, 701),
    (398, "scalargejoinsel", "f", 5, 701),
    (1300, "positionsel", "f", 4, 701),
    (1301, "positionjoinsel", "f", 5, 701),
    (1302, "contsel", "f", 4, 701),
    (1303, "contjoinsel", "f", 5, 701),
    (1814, "iclikesel", "f", 4, 701),
    (1815, "icnlikesel", "f", 4, 701),
    (1816, "iclikejoinsel", "f", 5, 701),
    (1817, "icnlikejoinsel", "f", 5, 701),
    (1818, "regexeqsel", "f", 4, 701),
    (1819, "likesel", "f", 4, 701),
    (1820, "icregexeqsel", "f", 4, 701),
    (1821, "regexnesel", "f", 4, 701),
    (1822, "nlikesel", "f", 4, 701),
    (1823, "icregexnesel", "f", 4, 701),
    (1824, "regexeqjoinsel", "f", 5, 701),
    (1825, "likejoinsel", "f", 5, 701),
    (1826, "icregexeqjoinsel", "f", 5, 701),
    (1827, "regexnejoinsel", "f", 5, 701),
    (1828, "nlikejoinsel", "f", 5, 701),
    (1829, "icregexnejoinsel", "f", 5, 701),
    (3169, "rangesel", "f", 4, 701),
    (3437, "prefixsel", "f", 4, 701),
    (3438, "prefixjoinsel", "f", 5, 701),
    (3560, "networksel", "f", 4, 701),
    (3561, "networkjoinsel", "f", 5, 701),
    (3686, "tsmatchsel", "f", 4, 701),
    (3687, "tsmatchjoinsel", "f", 5, 701),
    (3817, "arraycontsel", "f", 4, 701),
    (3818, "arraycontjoinsel", "f", 5, 701),
    (4243, "multirangesel", "f", 4, 701),
    (5040, "matchingsel", "f", 4, 701),
    (5041, "matchingjoinsel", "f", 5, 701),
];

/// What a restriction estimator takes: `(internal, oid, internal, integer)`.
pub(crate) const RESTRICT_ARGS: &[u32] = &[2281, 26, 2281, 23];

/// What a join estimator takes: `(internal, oid, internal, smallint, internal)`.
pub(crate) const JOIN_ARGS: &[u32] = &[2281, 26, 2281, 21, 2281];

pub(super) fn argtypes(oid: i64) -> Option<&'static [u32]> {
    FUNCS
        .iter()
        .find(|f| f.0 == oid)
        .map(|f| if f.3 == 4 { RESTRICT_ARGS } else { JOIN_ARGS })
}

/// The estimator `name` of the kind `join` picks, as `(oid, name)`.
pub(crate) fn estimator(name: &str, join: bool) -> Option<(i64, &'static str)> {
    let nargs = if join { 5 } else { 4 };
    FUNCS
        .iter()
        .find(|f| f.1 == name && f.3 == nargs)
        .map(|f| (f.0, f.1))
}
