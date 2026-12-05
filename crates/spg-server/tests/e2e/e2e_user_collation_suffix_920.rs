//! 9.2.0 — a collation the user created may be named `n_ci`, `n_cs` or
//! `n_bin`, and `expr COLLATE n_ci` uses it on the PostgreSQL wire. The
//! parser refused every name with a MySQL-looking suffix there, so the
//! name worked in `ORDER BY` and nowhere else. Names nobody created, and
//! MySQL's own, are still refused. Expected values are PostgreSQL 18.6's.

use crate::e2e_drop_column_920::{err, one};
use crate::e2e_table_locks_920::{connect, ok, spawn, unique_dir};

#[test]
fn created_collations_with_mysql_suffixes_are_usable() {
    let dir = unique_dir();
    let (child, addr) = spawn(&dir);
    let _guard = crate::common::ChildGuard(child);
    let mut s = connect(&addr);
    for n in ["n32_ci", "n32_cs", "n32_bin"] {
        ok(
            &mut s,
            &format!("create collation {n} (provider = icu, locale = 'en-US')"),
        );
    }
    for (sql, want) in [
        (
            "select 'a' collate n32_ci, 'b' collate n32_cs, 'c' collate n32_bin",
            "a|b|c",
        ),
        (
            "select 'a' < 'B' collate n32_ci, '_x' < 'a' collate n32_bin, 'a' = 'A' collate n32_cs",
            "t|t|f",
        ),
        (
            "select string_agg(s, '|' order by s collate n32_bin) \
             from (values ('a'),('B'),('_x'),('z')) t(s)",
            "_x|a|B|z",
        ),
    ] {
        assert_eq!(one(&mut s, sql), want, "{sql}");
    }
    for name in ["nosuch_ci", "utf8mb4_bin"] {
        let got = err(&mut s, &format!("select 'a' collate {name}"));
        assert!(
            got.contains(&format!(
                "collation \"{name}\" for encoding \"UTF8\" does not exist"
            )),
            "{name}: {got}"
        );
    }
}
