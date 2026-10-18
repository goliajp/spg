//! 9.2.0 — a foreign key that names no parent columns references the
//! parent's primary key, all of its columns, as on PostgreSQL 18.6: a
//! table with no primary key is refused (42704), a unique constraint or
//! an index is not one, and a key of another width is refused (42830).
//! SPG took the first B-tree index, so a one-column key to a two-column
//! primary key silently referenced one of its columns.
//!
//! Each statement's expected text is PostgreSQL 18.6's output for it, as
//! psql prints it unaligned: rows `|`-joined with `t` / `f` and NULL empty,
//! an error as `ERROR:  <SQLSTATE>: <message>`, a command by its tag.

use spg_engine::{Engine, QueryResult};
use spg_storage::Value;

fn shown(v: &Value<'_>) -> String {
    match v {
        Value::Null => String::new(),
        Value::Bool(b) => String::from(if *b { "t" } else { "f" }),
        other => spg_engine::eval::value_to_text(other),
    }
}

/// The message, without the object fields the wire sends apart.
fn text(msg: &str) -> String {
    msg.split('\n')
        .map(|l| spg_engine::error_fields::take_named(l).0)
        .collect::<Vec<_>>()
        .join("\n")
}

fn run(e: &mut Engine, sql: &str) -> String {
    match e.execute(sql) {
        Ok(QueryResult::Rows { rows, .. }) => rows
            .iter()
            .map(|r| r.values.iter().map(shown).collect::<Vec<_>>().join("|"))
            .collect::<Vec<_>>()
            .join("\n"),
        Ok(_) => String::new(),
        Err(err) => {
            let (code, msg) = spg_engine::sqlstate::error_to_wire(&err);
            let msg = msg.strip_prefix("parse: ").unwrap_or(&msg).to_string();
            format!("ERROR:  {code}: {}", text(&msg))
        }
    }
}

fn replay(cases: &[(&str, &str)]) -> Engine {
    let mut e = Engine::new();
    for (sql, want) in cases {
        let got = run(&mut e, sql);
        let tag = want.starts_with(|c: char| c.is_ascii_uppercase())
            && want
                .chars()
                .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == ' ');
        if tag {
            assert!(!got.starts_with("ERROR"), "{sql}: {got}");
        } else {
            assert_eq!(&got, want, "{sql}");
        }
    }
    e
}

#[test]
fn an_omitted_parent_column_list_is_the_primary_key() {
    let mut e = replay(CASES);
    // the composite key is enforced on both columns
    let got = run(&mut e, "INSERT INTO c3 VALUES (1, 3)");
    assert!(
        got.starts_with("ERROR:  23503: ") && got.contains("\"c3_x_y_fkey\""),
        "{got}"
    ); // a self-reference names the key the statement declares, table-level too
    run(
        &mut e,
        "CREATE TABLE c8 (id int, parent int REFERENCES c8, PRIMARY KEY (id))",
    );
    assert_eq!(
        run(
            &mut e,
            "SELECT pg_get_constraintdef(oid) FROM pg_constraint WHERE conname = 'c8_parent_fkey'"
        ),
        "FOREIGN KEY (parent) REFERENCES c8(id)"
    );
}

const CASES: &[(&str, &str)] = &[
    ("CREATE TABLE nopk (a int)", "CREATE TABLE"),
    ("CREATE TABLE uq (a int UNIQUE)", "CREATE TABLE"),
    (
        "CREATE TABLE cpk (a int, b int, PRIMARY KEY (a, b))",
        "CREATE TABLE",
    ),
    ("CREATE TABLE pk (a int PRIMARY KEY)", "CREATE TABLE"),
    (
        "CREATE TABLE c1 (x int REFERENCES nopk)",
        "ERROR:  42704: there is no primary key for referenced table \"nopk\"",
    ),
    (
        "CREATE TABLE c2 (x int REFERENCES uq)",
        "ERROR:  42704: there is no primary key for referenced table \"uq\"",
    ),
    (
        "CREATE TABLE c3 (x int, y int, FOREIGN KEY (x, y) REFERENCES cpk)",
        "CREATE TABLE",
    ),
    (
        "CREATE TABLE c4 (x int REFERENCES cpk)",
        "ERROR:  42830: number of referencing and referenced columns for foreign key disagree",
    ),
    (
        "CREATE TABLE c5 (x int, y int, FOREIGN KEY (x, y) REFERENCES pk)",
        "ERROR:  42830: number of referencing and referenced columns for foreign key disagree",
    ),
    (
        "CREATE TABLE c6 (id int PRIMARY KEY, parent int REFERENCES c6)",
        "CREATE TABLE",
    ),
    ("CREATE TABLE c7 (x int REFERENCES pk)", "CREATE TABLE"),
    (
        "ALTER TABLE c7 ADD FOREIGN KEY (x) REFERENCES nopk",
        "ERROR:  42704: there is no primary key for referenced table \"nopk\"",
    ),
    (
        "SELECT conname, pg_get_constraintdef(oid) FROM pg_constraint WHERE contype = 'f' ORDER BY 1",
        "c3_x_y_fkey|FOREIGN KEY (x, y) REFERENCES cpk(a, b)\nc6_parent_fkey|FOREIGN KEY (parent) REFERENCES c6(id)\nc7_x_fkey|FOREIGN KEY (x) REFERENCES pk(a)",
    ),
    ("INSERT INTO cpk VALUES (1, 2)", "INSERT 0 1"),
    ("INSERT INTO c3 VALUES (1, 2)", "INSERT 0 1"),
];
