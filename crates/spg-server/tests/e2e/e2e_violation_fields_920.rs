//! 9.2.0 — the schema and table fields of an error, as PostgreSQL fills
//! them: on a constraint violation only, naming the table the violation
//! is reported on, in the schema it is in. SPG named `public` for every
//! table, put the internal key `s9\0u` in two messages and the schema in
//! the table field of a duplicate key, filled the fields for a missing
//! column, and left them off a CHECK violation. Checked over both the
//! simple and the extended protocol. Expected values are PostgreSQL
//! 18.6's.

use crate::e2e_drop_column_920::start;
use crate::e2e_error_position_900::{PgMessage, field, query, read_until_ready, send_msg};
use crate::e2e_table_locks_920::{ok, unique_dir};
use std::net::TcpStream;

fn extended(s: &mut TcpStream, sql: &str) -> Vec<PgMessage> {
    let mut parse = b"\0".to_vec();
    parse.extend_from_slice(sql.as_bytes());
    parse.extend_from_slice(&[0, 0, 0]);
    send_msg(s, b'P', &parse);
    send_msg(s, b'B', &[0, 0, 0, 0, 0, 0, 0]);
    send_msg(s, b'E', &[0, 0, 0, 0, 0]);
    send_msg(s, b'S', &[]);
    read_until_ready(s)
}

/// `(message, schema, table, constraint, column, detail)` of the error.
fn fields(msgs: &[PgMessage]) -> [Option<String>; 6] {
    let e = msgs.iter().find(|m| m.ty == b'E').expect("an error");
    (*b"MstncD").map(|c| field(&e.body, c))
}

fn some(v: [&str; 6]) -> [Option<String>; 6] {
    v.map(|x| (!x.is_empty()).then(|| x.to_string()))
}

#[test]
fn a_violation_names_its_table_and_schema() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE SCHEMA s9",
        "CREATE TABLE s9.q (a int PRIMARY KEY, b int NOT NULL, c int CHECK (c > 0), d int REFERENCES s9.q(a))",
        "INSERT INTO s9.q VALUES (1, 1, 1, NULL)",
        "CREATE TABLE s9.c (a int REFERENCES s9.q(a))",
        "INSERT INTO s9.c VALUES (1)",
        "CREATE TABLE s9.u (a int, b int)",
        "INSERT INTO s9.u VALUES (1, NULL), (1, NULL)",
    ] {
        ok(&mut s, sql);
    }
    let cases = [
        (
            "INSERT INTO s9.q VALUES (1, 1, 1, NULL)",
            [
                "duplicate key value violates unique constraint \"q_pkey\"",
                "s9",
                "q",
                "q_pkey",
                "",
                "Key (a)=(1) already exists.",
            ],
        ),
        (
            "INSERT INTO s9.q VALUES (2, NULL, 1, NULL)",
            [
                "null value in column \"b\" of relation \"q\" violates not-null constraint",
                "s9",
                "q",
                "",
                "b",
                "Failing row contains (2, null, 1, null).",
            ],
        ),
        (
            "INSERT INTO s9.q VALUES (3, 1, 0, NULL)",
            [
                "new row for relation \"q\" violates check constraint \"q_c_check\"",
                "s9",
                "q",
                "q_c_check",
                "",
                "Failing row contains (3, 1, 0, null).",
            ],
        ),
        (
            "DELETE FROM s9.q WHERE a = 1",
            [
                "update or delete on table \"q\" violates foreign key constraint \"c_a_fkey\" on table \"c\"",
                "s9",
                "c",
                "c_a_fkey",
                "",
                "Key (a)=(1) is still referenced from table \"c\".",
            ],
        ),
        (
            "CREATE UNIQUE INDEX ui ON s9.u (a)",
            [
                "could not create unique index \"ui\"",
                "s9",
                "u",
                "ui",
                "",
                "Key (a)=(1) is duplicated.",
            ],
        ),
        (
            "ALTER TABLE s9.u ALTER COLUMN b SET NOT NULL",
            [
                "column \"b\" of relation \"u\" contains null values",
                "s9",
                "u",
                "",
                "b",
                "",
            ],
        ),
        (
            "MERGE INTO s9.q USING (SELECT 1 AS k) x ON false WHEN NOT MATCHED THEN INSERT VALUES (1, 1, 1, NULL)",
            [
                "duplicate key value violates unique constraint \"q_pkey\"",
                "s9",
                "q",
                "q_pkey",
                "",
                "Key (a)=(1) already exists.",
            ],
        ),
        (
            "UPDATE s9.q SET a = 5 WHERE a = 1",
            [
                "update or delete on table \"q\" violates foreign key constraint \"c_a_fkey\" on table \"c\"",
                "s9",
                "c",
                "c_a_fkey",
                "",
                "Key (a)=(1) is still referenced from table \"c\".",
            ],
        ),
        (
            "ALTER TABLE s9.u ADD PRIMARY KEY (a)",
            [
                "could not create unique index \"u_pkey\"",
                "s9",
                "u",
                "u_pkey",
                "",
                "Key (a)=(1) is duplicated.",
            ],
        ),
        (
            "ALTER TABLE s9.u ADD PRIMARY KEY (b)",
            [
                "column \"b\" of relation \"u\" contains null values",
                "s9",
                "u",
                "",
                "b",
                "",
            ],
        ),
        (
            "UPDATE s9.q SET nosuch = 1",
            [
                "column \"nosuch\" of relation \"q\" does not exist",
                "",
                "",
                "",
                "",
                "",
            ],
        ),
    ];
    for (sql, want) in cases {
        assert_eq!(fields(&query(&mut s, sql)), some(want), "simple: {sql}");
        assert_eq!(
            fields(&extended(&mut s, sql)),
            some(want),
            "extended: {sql}"
        );
    }
    let _ = child.kill();
}
