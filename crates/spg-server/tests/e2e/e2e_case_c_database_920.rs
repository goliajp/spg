//! 9.2.0 — in a database created under `C`, PostgreSQL 18.6 changes the
//! case of ASCII letters alone wherever no collation is given (or
//! `default` is): in `upper`, `lower`, `initcap` and `casefold`, in
//! `ILIKE`, in `~*` and in a regular expression's `i` flag. SPG mapped
//! every letter there, so `upper('é')` was `É` where PostgreSQL answers
//! `é`. Expected values are PostgreSQL 18.6's in a database created with
//! `locale 'C'`.

use crate::common;
use crate::e2e_copy_903::rows;
use crate::e2e_table_locks_920::{connect, unique_dir};

#[test]
fn a_c_database_changes_the_case_of_ascii_letters_alone() {
    let dir = unique_dir();
    let (child, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("d.spgdb"))
        .arg("-")
        .arg_path(&dir.join("d.wal"))
        .with_pgwire()
        .env("SPG_LC_COLLATE", "C")
        .spawn();
    let _child = common::ChildGuard(child);
    let mut s = connect(&addrs.pgwire.expect("pgwire"));
    for sql in [
        "create table t (a text, b text collate \"en_US\")",
        "insert into t values ('Éa', 'Éa'), ('éA', 'éA')",
    ] {
        rows(&mut s, sql);
    }
    for (sql, want) in [
        (
            "select upper('é'), lower('É'), initcap('éa éb'), 'é' ilike 'É', 'é' ~* 'É', \
             'A' ilike 'a', 'A' ~* 'a'",
            "é|É|éA éB|f|f|t|t",
        ),
        (
            "select upper('é' collate \"default\"), 'é' collate \"default\" ilike 'É', \
             upper('é' collate \"en_US\"), 'é' collate \"en_US\" ~* 'É'",
            "é|f|É|t",
        ),
        (
            "select regexp_replace('éÉ', 'é', 'x', 'gi'), regexp_like('É', 'é', 'i'), \
             casefold('É')",
            "xÉ|f|É",
        ),
        (
            "select a, upper(a), lower(a), upper(b) from t order by 1",
            "Éa|ÉA|Éa|ÉA\néA|éA|éa|ÉA",
        ),
        // the compiled filters and grouping, beside the projection above
        ("select count(*) from t where a ilike 'éa'", "1"),
        ("select count(*) from t where b ilike 'éa'", "2"),
        ("select count(*) from t where a ~* 'éa'", "1"),
        ("select count(*) from t where upper(a) = 'ÉA'", "1"),
        ("select upper(a) from t group by 1 order by 1", "ÉA\néA"),
    ] {
        let mut got = rows(&mut s, sql);
        got.truncate(got.trim_end_matches('\n').len());
        assert_eq!(got, want, "{sql}");
    }
}
