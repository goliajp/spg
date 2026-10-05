//! 9.2.0 — `DROP SCHEMA` reaches what outside the schema depends on what
//! it holds: views reading its relations or calling its functions,
//! foreign keys to its tables, columns and composite fields of its types,
//! defaults drawing from its sequences. RESTRICT names each right after the
//! object it depends on; CASCADE takes them. They were left dangling. A
//! `nextval` default dropped stops the numbering, and a composite type in
//! a schema is listed in `pg_class` by its own name. Expected values are
//! PostgreSQL 18.6's.

use crate::e2e_collations_920::notices;
use crate::e2e_drop_column_920::{one, start};
use crate::e2e_table_locks_920::{err_detail, ok, unique_dir};

fn run(s: &mut std::net::TcpStream, sqls: &[&str]) {
    for sql in sqls {
        ok(s, sql);
    }
}

fn refusal(lines: &[&str]) -> (String, String) {
    (
        "2BP01 cannot drop schema ci1 because other objects depend on it".into(),
        lines.join("\n"),
    )
}

fn cascade(lines: &[&str]) -> Vec<(String, String)> {
    let detail: Vec<String> = lines
        .iter()
        .map(|l| format!("drop cascades to {l}"))
        .collect();
    vec![(
        format!("drop cascades to {} other objects", lines.len()),
        detail.join("\n"),
    )]
}

#[test]
fn views_columns_and_keys_outside_go_with_the_schema() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    run(
        &mut s,
        &[
            "CREATE SCHEMA ci1",
            "CREATE SCHEMA ci2",
            "CREATE TABLE ci1.t (a int)",
            "CREATE TYPE ci1.e AS ENUM ('x')",
            "CREATE FUNCTION ci1.f() RETURNS int LANGUAGE sql AS 'SELECT 1'",
            "CREATE VIEW ci2.v AS SELECT a FROM ci1.t",
            "CREATE TABLE ci2.u (b ci1.e, k int)",
            "CREATE TABLE ci1.p (id int PRIMARY KEY)",
            "CREATE TABLE ci2.c (id int REFERENCES ci1.p)",
            "CREATE VIEW ci2.fv AS SELECT ci1.f() AS x",
        ],
    );
    assert_eq!(
        err_detail(&mut s, "DROP SCHEMA ci1"),
        refusal(&[
            "table ci1.t depends on schema ci1",
            "view ci2.v depends on table ci1.t",
            "type ci1.e depends on schema ci1",
            "column b of table ci2.u depends on type ci1.e",
            "function ci1.f() depends on schema ci1",
            "view ci2.fv depends on function ci1.f()",
            "table ci1.p depends on schema ci1",
            "constraint c_id_fkey on table ci2.c depends on table ci1.p",
        ])
    );
    assert_eq!(
        notices(&mut s, "DROP SCHEMA ci1 CASCADE"),
        cascade(&[
            "table ci1.t",
            "view ci2.v",
            "type ci1.e",
            "column b of table ci2.u",
            "function ci1.f()",
            "view ci2.fv",
            "table ci1.p",
            "constraint c_id_fkey on table ci2.c",
        ])
    );
    for (sql, want) in [
        (
            "SELECT string_agg(relname, ' ' ORDER BY relname) FROM pg_class \
             WHERE relnamespace = 'ci2'::regnamespace",
            "c u",
        ),
        (
            "SELECT count(*) FROM pg_constraint WHERE conrelid = 'ci2.c'::regclass",
            "0",
        ),
        (
            "SELECT string_agg(attname, ' ') FROM pg_attribute \
             WHERE attrelid = 'ci2.u'::regclass AND attnum > 0 AND NOT attisdropped",
            "k",
        ),
    ] {
        assert_eq!(one(&mut s, sql), want, "{sql}");
    }
    let _ = child.kill();
}

#[test]
fn views_over_views_fields_and_defaults_outside_go_too() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    run(
        &mut s,
        &[
            "CREATE SCHEMA ci1",
            "CREATE SCHEMA ci2",
            "CREATE TABLE ci1.t (a int)",
            "CREATE VIEW ci1.v AS SELECT a FROM ci1.t",
            "CREATE VIEW ci2.vv AS SELECT a FROM ci1.v",
            "CREATE MATERIALIZED VIEW ci2.mv AS SELECT a FROM ci1.t",
            "CREATE TYPE ci1.e AS ENUM ('x')",
            "CREATE TYPE ci2.comp AS (f ci1.e, g int)",
            "CREATE SEQUENCE ci1.q",
            "CREATE TABLE ci2.d (k int DEFAULT nextval('ci1.q'))",
        ],
    );
    assert_eq!(
        err_detail(&mut s, "DROP SCHEMA ci1"),
        refusal(&[
            "table ci1.t depends on schema ci1",
            "materialized view ci2.mv depends on table ci1.t",
            "view ci1.v depends on schema ci1",
            "view ci2.vv depends on view ci1.v",
            "type ci1.e depends on schema ci1",
            "column f of composite type ci2.comp depends on type ci1.e",
            "sequence ci1.q depends on schema ci1",
            "default value for column k of table ci2.d depends on sequence ci1.q",
        ])
    );
    assert_eq!(
        notices(&mut s, "DROP SCHEMA ci1 CASCADE"),
        cascade(&[
            "table ci1.t",
            "materialized view ci2.mv",
            "view ci1.v",
            "view ci2.vv",
            "type ci1.e",
            "column f of composite type ci2.comp",
            "sequence ci1.q",
            "default value for column k of table ci2.d",
        ])
    );
    for (sql, want) in [
        (
            "SELECT string_agg(relname, ' ' ORDER BY relname) FROM pg_class \
             WHERE relnamespace = 'ci2'::regnamespace",
            "comp d",
        ),
        (
            "SELECT count(*) FROM pg_attrdef WHERE adrelid = 'ci2.d'::regclass",
            "0",
        ),
        (
            "SELECT string_agg(attname, ' ' ORDER BY attnum) FROM pg_attribute \
             WHERE attrelid = 'ci2.comp'::regclass AND attnum > 0 AND NOT attisdropped",
            "g",
        ),
    ] {
        assert_eq!(one(&mut s, sql), want, "{sql}");
    }
    let _ = child.kill();
}

#[test]
fn a_dropped_nextval_default_stops_numbering() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    run(
        &mut s,
        &[
            "CREATE SEQUENCE ddq",
            "CREATE TABLE dd (k int DEFAULT nextval('ddq'), s serial)",
            "ALTER TABLE dd ALTER k DROP DEFAULT",
            "ALTER TABLE dd ALTER s DROP DEFAULT",
            "INSERT INTO dd (k, s) VALUES (NULL, 5)",
            "INSERT INTO dd (s) VALUES (6)",
        ],
    );
    for (sql, want) in [
        (
            "SELECT count(*) FROM pg_attrdef WHERE adrelid = 'dd'::regclass",
            "0",
        ),
        (
            "SELECT string_agg(coalesce(k::text, '-') || ':' || s, ' ' ORDER BY s) FROM dd",
            "-:5 -:6",
        ),
        (
            "SELECT string_agg(relname, ' ' ORDER BY relname) FROM pg_class \
             WHERE relname LIKE 'dd%'",
            "dd dd_s_seq ddq",
        ),
    ] {
        assert_eq!(one(&mut s, sql), want, "{sql}");
    }
    let _ = child.kill();
}

#[test]
fn a_view_calling_the_schemas_aggregate_goes_with_it() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    run(
        &mut s,
        &[
            "CREATE SCHEMA ci1",
            "CREATE SCHEMA ci2",
            "CREATE AGGREGATE ci1.ag(int) (sfunc = int4pl, stype = int)",
            "CREATE TABLE ci2.x (a int)",
            "CREATE VIEW ci2.av AS SELECT ci1.ag(a) AS s FROM ci2.x",
        ],
    );
    assert_eq!(
        err_detail(&mut s, "DROP SCHEMA ci1"),
        refusal(&[
            "function ci1.ag(integer) depends on schema ci1",
            "view ci2.av depends on function ci1.ag(integer)",
        ])
    );
    assert_eq!(
        notices(&mut s, "DROP SCHEMA ci1 CASCADE"),
        cascade(&["function ci1.ag(integer)", "view ci2.av"])
    );
    assert_eq!(
        one(
            &mut s,
            "SELECT string_agg(relname, ' ') FROM pg_class \
             WHERE relnamespace = 'ci2'::regnamespace"
        ),
        "x"
    );
    let _ = child.kill();
}
