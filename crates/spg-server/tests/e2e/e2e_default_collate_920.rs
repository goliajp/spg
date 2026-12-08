//! 9.2.0 — a COLLATE after a column's or a domain's DEFAULT is the
//! column's (or domain's) own collation, not part of the default, as
//! PostgreSQL 18.6's grammar reads it; one inside parentheses, or after
//! ALTER COLUMN SET DEFAULT, stays in the expression. Expected values are
//! PostgreSQL 18.6's.

use crate::e2e_domain_modifiers_920::check;
use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::unique_dir;

const COLUMNS: &str = "select attname, attcollation::regcollation, pg_get_expr(adbin, adrelid) from pg_attribute a left join pg_attrdef d on d.adrelid = a.attrelid and d.adnum = a.attnum where attrelid = 't1'::regclass and attnum > 0 order by attnum";

#[test]
fn a_collate_after_a_default_is_the_columns() {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    check(
        &mut s,
        &[
            (
                "create table t1 (a text default 'd' collate \"C\" not null, c text default ('f' collate \"C\"))",
                "",
            ),
            (
                "alter table t1 add column b text default 'e' collate \"POSIX\"",
                "",
            ),
            (
                COLUMNS,
                "a|\"C\"|'d'::text\nc|\"default\"|('f'::text COLLATE \"C\")\nb|\"POSIX\"|'e'::text",
            ),
            (
                "create table t5 (a text default 'x' || 'y' collate \"POSIX\")",
                "",
            ),
            (
                "select attcollation::regcollation, pg_get_expr(adbin, adrelid) from pg_attribute a join pg_attrdef d on d.adrelid = a.attrelid and d.adnum = a.attnum where attrelid = 't5'::regclass",
                "\"POSIX\"|('x'::text || 'y'::text)",
            ),
            (
                "create table t6 (a text collate \"POSIX\" default 'd' collate \"C\")",
                "ERROR:  42601: multiple COLLATE clauses not allowed",
            ),
            (
                "create table t3 (a text default 'd' collate \"nope\")",
                "ERROR:  42704: collation \"nope\" for encoding \"UTF8\" does not exist",
            ),
            (
                "create table t4 (a int default 1 collate \"C\")",
                "ERROR:  42804: collations are not supported by type integer",
            ),
            ("create domain dd as text default 'd' collate \"C\"", ""),
            (
                "select typcollation::regcollation, typdefault from pg_type where typname = 'dd'",
                "\"C\"|'d'::text",
            ),
        ],
    );
}
