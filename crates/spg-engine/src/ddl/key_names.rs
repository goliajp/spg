//! The name a UNIQUE constraint added without one takes, chosen as it is
//! added and kept: PostgreSQL 18.6's `<table>_<columns>_key`, then `_key1`,
//! `_key2`, … past the names the table's keys and indexes hold; MySQL
//! 9.7.2's first column, then `_2`, `_3`, … past its index names. A second
//! UNIQUE over the same columns is a second constraint under both.

use alloc::string::String;
use alloc::vec::Vec;

use super::truncate_ident;

pub(super) fn choose_key_name(
    table: &spg_storage::Table,
    tname: &str,
    columns: &[String],
    mysql: bool,
) -> String {
    // a key's own index is named for it, so the keys' names stand for theirs
    let declared =
        (table.indices().iter()).filter(|i| !i.constraint_backing && !i.constraint_internal);
    let mut taken: Vec<String> = declared.map(|i| i.name.clone()).collect();
    let keys = table.schema().uniqueness_constraints.iter();
    taken.extend(keys.map(|uc| crate::system_catalog::pg_unique_conname(table, uc, tname)));
    let free = |n: &String| !taken.iter().any(|t| t.eq_ignore_ascii_case(n));
    if mysql {
        let first = &columns[0];
        let mut cand = first.clone();
        let mut n = 2u32;
        while !free(&cand) {
            cand = alloc::format!("{first}_{n}");
            n += 1;
        }
        return cand;
    }
    let rel = spg_sql::namespace::relname(tname);
    let mut base = alloc::format!("{rel}_{}_key", columns.join("_"));
    truncate_ident(&mut base);
    let mut cand = base.clone();
    let mut n = 1u32;
    while !free(&cand) {
        cand = alloc::format!("{base}{n}");
        truncate_ident(&mut cand);
        n += 1;
    }
    cand
}
