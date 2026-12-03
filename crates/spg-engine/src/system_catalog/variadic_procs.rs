// CODEGEN: PostgreSQL 18.6's pg_proc rows of the VARIADIC built-ins the other lists leave out
//! The built-ins whose last parameter is VARIADIC that the other lists
//! leave out, as PostgreSQL 18.6's `pg_proc` lists them: the multirange
//! constructors of several ranges, the hypothetical-set aggregates and
//! what they are built of, and the ones a partition's constraint and a
//! restored statistic name.

/// `(oid, proname, prokind, pronargs, prorettype)`.
pub(crate) const FUNCS: &[(i64, &str, &str, i32, i64)] = &[
    (3971, "ordered_set_transition_multi", "f", 2, 2281),
    (3986, "rank", "a", 1, 20),
    (3987, "rank_final", "f", 2, 20),
    (3988, "percent_rank", "a", 1, 701),
    (3989, "percent_rank_final", "f", 2, 701),
    (3990, "cume_dist", "a", 1, 701),
    (3991, "cume_dist_final", "f", 2, 701),
    (3992, "dense_rank", "a", 1, 20),
    (3993, "dense_rank_final", "f", 2, 20),
    (4282, "int4multirange", "f", 1, 4451),
    (4285, "nummultirange", "f", 1, 4532),
    (4288, "tsmultirange", "f", 1, 4533),
    (4291, "tstzmultirange", "f", 1, 4534),
    (4294, "datemultirange", "f", 1, 4535),
    (4297, "int8multirange", "f", 1, 4536),
    (5028, "satisfies_hash_partition", "f", 4, 16),
    (6362, "pg_restore_relation_stats", "f", 1, 16),
    (6363, "pg_restore_attribute_stats", "f", 1, 16),
];

/// Their argument types, by oid.
#[rustfmt::skip]
const ARGTYPES: &[(i64, &[u32])] = &[
    (3971, &[2281, 2276]),
    (3986, &[2276]),
    (3987, &[2281, 2276]),
    (3988, &[2276]),
    (3989, &[2281, 2276]),
    (3990, &[2276]),
    (3991, &[2281, 2276]),
    (3992, &[2276]),
    (3993, &[2281, 2276]),
    (4282, &[3905]),
    (4285, &[3907]),
    (4288, &[3909]),
    (4291, &[3911]),
    (4294, &[3913]),
    (4297, &[3927]),
    (5028, &[26, 23, 23, 2276]),
    (6362, &[2276]),
    (6363, &[2276]),
];

pub(super) fn argtypes(oid: i64) -> Option<&'static [u32]> {
    ARGTYPES.iter().find(|(o, _)| *o == oid).map(|(_, a)| *a)
}

/// `(provolatile, proparallel)` of the ones that are not immutable and
/// parallel safe.
pub(super) fn attrs(oid: i64) -> Option<(u8, u8)> {
    matches!(oid, 6362 | 6363).then_some((b'v', b'u'))
}

/// Their descriptions in `pg_description`.
pub(super) const DESCRIPTIONS: &[(u32, &str)] = &[
    (3971, "aggregate transition function"),
    (3986, "rank of hypothetical row"),
    (3987, "aggregate final function"),
    (3988, "fractional rank of hypothetical row"),
    (3989, "aggregate final function"),
    (3990, "cumulative distribution of hypothetical row"),
    (3991, "aggregate final function"),
    (3992, "rank of hypothetical row without gaps"),
    (3993, "aggregate final function"),
    (4282, "int4multirange constructor"),
    (4285, "nummultirange constructor"),
    (4288, "tsmultirange constructor"),
    (4291, "tstzmultirange constructor"),
    (4294, "datemultirange constructor"),
    (4297, "int8multirange constructor"),
    (5028, "hash partition CHECK constraint"),
    (6362, "restore statistics on relation"),
    (6363, "restore statistics on attribute"),
];
