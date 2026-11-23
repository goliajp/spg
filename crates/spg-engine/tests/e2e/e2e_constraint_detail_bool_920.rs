//! 9.2.0 — a constraint's DETAIL writes each value as its type's output
//! does, a boolean as `t` / `f` where SPG wrote `true` / `false`: CHECK and
//! NOT NULL failing rows, unique and foreign keys, a duplicated unique
//! index key. Expected values are PostgreSQL 18.6's.

use spg_engine::Engine;

#[test]
fn a_boolean_in_a_constraint_detail_is_t_or_f() {
    let mut e = Engine::new();
    for sql in [
        "CREATE TABLE cb (b bool CHECK (b))",
        "CREATE TABLE ub (b bool UNIQUE)",
        "INSERT INTO ub VALUES (true)",
        "CREATE TABLE fp (b bool PRIMARY KEY)",
        "CREATE TABLE fc (b bool REFERENCES fp)",
        "INSERT INTO fp VALUES (true)",
        "INSERT INTO fc VALUES (true)",
        "CREATE TABLE db (b bool)",
        "INSERT INTO db VALUES (false), (false)",
    ] {
        e.execute(sql).unwrap();
    }
    for (sql, detail) in [
        ("INSERT INTO cb VALUES (false)", "Failing row contains (f)."),
        (
            "INSERT INTO ub VALUES (true)",
            "Key (b)=(t) already exists.",
        ),
        (
            "INSERT INTO fc VALUES (false)",
            "Key (b)=(f) is not present in table \"fp\".",
        ),
        (
            "DELETE FROM fp",
            "Key (b)=(t) is still referenced from table \"fc\".",
        ),
        (
            "CREATE UNIQUE INDEX dbi ON db (b)",
            "Key (b)=(f) is duplicated.",
        ),
    ] {
        let got = e.execute(sql).unwrap_err().to_string();
        assert!(got.contains(detail), "{sql}: {got}");
    }
}
