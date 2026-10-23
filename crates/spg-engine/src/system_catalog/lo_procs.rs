//! The large-object functions, as PostgreSQL 18.6's `pg_proc` lists them:
//! libpq's large-object interface finds them here by name and calls them
//! by number, which is how pg_dump reads and writes large objects.

/// `(oid, name, kind, nargs, rettype)`, as `PG_PROC_FUNCS` lists a function.
#[rustfmt::skip]
pub(crate) const FUNCS: &[(i64, &str, &str, i32, i64)] = &[
    (715, "lo_create", "f", 1, 26),
    (952, "lo_open", "f", 2, 23),
    (953, "lo_close", "f", 1, 23),
    (954, "loread", "f", 2, 17),
    (955, "lowrite", "f", 2, 23),
    (956, "lo_lseek", "f", 3, 23),
    (957, "lo_creat", "f", 1, 26),
    (958, "lo_tell", "f", 1, 23),
    (964, "lo_unlink", "f", 1, 23),
    (1004, "lo_truncate", "f", 2, 23),
    (3170, "lo_lseek64", "f", 3, 20),
    (3171, "lo_tell64", "f", 1, 20),
    (3172, "lo_truncate64", "f", 2, 23),
    (3457, "lo_from_bytea", "f", 2, 26),
    (3458, "lo_get", "f", 1, 17),
    (3459, "lo_get", "f", 3, 17),
    (3460, "lo_put", "f", 3, 2278),
];

/// Their argument types, by oid.
#[rustfmt::skip]
const ARGTYPES: &[(i64, &[u32])] = &[
    (715, &[26]),
    (952, &[26, 23]),
    (953, &[23]),
    (954, &[23, 23]),
    (955, &[23, 17]),
    (956, &[23, 23, 23]),
    (957, &[23]),
    (958, &[23]),
    (964, &[26]),
    (1004, &[23, 23]),
    (3170, &[23, 20, 23]),
    (3171, &[23]),
    (3172, &[23, 20]),
    (3457, &[26, 17]),
    (3458, &[26]),
    (3459, &[26, 20, 23]),
    (3460, &[26, 20, 17]),
];

pub(crate) fn argtypes(oid: i64) -> Option<&'static [u32]> {
    ARGTYPES.iter().find(|(o, _)| *o == oid).map(|(_, a)| *a)
}
