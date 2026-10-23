//! 9.2.0 — the large-object functions in `pg_proc`, as PostgreSQL 18.6
//! lists them, where libpq looks them up to call them by number; they were
//! missing. A quoted number is taken where an OID or an integer goes, as
//! pg_dump writes `lo_create('4242')`; SPG refused that as a function that
//! does not exist, so a dump holding large objects could not be restored.
//! `lo_creat`'s argument is an open mode and the OID is always picked; SPG
//! took the mode for the OID.

use crate::e2e_before_row_triggers_920::check;

#[test]
fn large_object_functions_as_postgresql_has_them() {
    check(FUNCTIONS);
}

const FUNCTIONS: &[(&str, &str)] = &[
    (
        "select oid, proname, pronargs, prorettype, proargtypes::text, provolatile from pg_proc where proname in ('lo_open', 'lo_close', 'lo_creat', 'lo_create', 'lo_unlink', 'lo_lseek', 'lo_lseek64', 'lo_tell', 'lo_tell64', 'lo_truncate', 'lo_truncate64', 'loread', 'lowrite', 'lo_get', 'lo_put', 'lo_from_bytea') order by oid",
        "715|lo_create|1|26|26|v\n952|lo_open|2|23|26 23|v\n953|lo_close|1|23|23|v\n954|loread|2|17|23 23|v\n955|lowrite|2|23|23 17|v\n956|lo_lseek|3|23|23 23 23|v\n957|lo_creat|1|26|23|v\n958|lo_tell|1|23|23|v\n964|lo_unlink|1|23|26|v\n1004|lo_truncate|2|23|23 23|v\n3170|lo_lseek64|3|20|23 20 23|v\n3171|lo_tell64|1|20|23|v\n3172|lo_truncate64|2|23|23 20|v\n3457|lo_from_bytea|2|26|26 17|v\n3458|lo_get|1|17|26|v\n3459|lo_get|3|17|26 20 23|v\n3460|lo_put|3|2278|26 20 17|v",
    ),
    ("select pg_catalog.lo_create('4242')", "4242"),
    ("select lo_creat(393216) <> 393216", "t"),
    ("select pg_catalog.lo_open('4242', 131072)", "0"),
    ("select lo_unlink('4242')", "1"),
    (
        "select lo_unlink('4242')",
        "ERROR:  large object 4242 does not exist",
    ),
    (
        "select lo_get(4242)",
        "ERROR:  large object 4242 does not exist",
    ),
    ("select lo_create(0) > 0", "t"),
];
