//! 9.2.0 — a table's row type has its array type, as PostgreSQL 18.6's:
//! `t[]` is a type, a column of it is `t[]`, and an `ARRAY[ROW(…)::t]` is a
//! `t[]` to `pg_typeof`, where SPG said `record[]`; a system catalog's row
//! type is one too (`'pg_class'::regtype` is 83). Expected values are
//! PostgreSQL's.

use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::Engine;

#[test]
fn a_tables_row_type_has_an_array_type() {
    let mut e = Engine::new();
    for (sql, want) in [
        (r#"create table t (a int, b text)"#, r#""#),
        (
            r#"select 'pg_class'::regtype::oid, 'pg_class'::regtype, 'pg_type'::regtype::oid, 'pg_attribute'::regtype::oid"#,
            r#"83|pg_class|71|75"#,
        ),
        (
            r#"select 't'::regtype, 't[]'::regtype, pg_typeof(array[row(1,'x')::t])"#,
            r#"t|t[]|t[]"#,
        ),
        (r#"create table tl (id int, x t[])"#, r#""#),
        (
            r#"select format_type(atttypid, atttypmod) from pg_attribute where attrelid = 'tl'::regclass and attname = 'x'"#,
            r#"t[]"#,
        ),
        (
            r#"select typname, typcategory from pg_type where oid = (select typarray from pg_type where typname = 't')"#,
            r#"_t|A"#,
        ),
        (
            r#"select typname from pg_type where oid = (select atttypid from pg_attribute where attrelid = 'tl'::regclass and attname = 'x')"#,
            r#"_t"#,
        ),
        (r#"insert into tl values (1, array[row(1,'x')::t])"#, r#""#),
        (r#"select x, x[1].b from tl"#, r#"{"(1,x)"}|x"#),
    ] {
        assert_eq!(run(&mut e, sql), want, "{sql}");
    }
}
