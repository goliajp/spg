//! 9.2.0 — a column default that calls `nextval` inside an expression,
//! or on a column that is not an integer, draws from the sequence for
//! each row it fills, left to right across a row's columns, as on
//! PostgreSQL 18.6: in an INSERT, in DEFAULT VALUES, in `SET col =
//! DEFAULT` and when ALTER TABLE adds the column. SPG refused the text
//! column at CREATE TABLE and failed every other INSERT with "nextval()
//! requires a sequence resolver". Expected values are PostgreSQL 18.6's.

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_default_draws_from_its_sequence_per_row() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE SEQUENCE hs",
        "CREATE TABLE h1 (id int, code text DEFAULT 'x' || nextval('hs'), \
         t text DEFAULT nextval('hs'), n numeric DEFAULT nextval('hs') * 10, \
         b bigint DEFAULT nextval('hs') + 100)",
        "INSERT INTO h1 (id) VALUES (1), (2)",
        "INSERT INTO h1 (id, code) VALUES (3, 'given')",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        one(
            &mut s,
            "SELECT string_agg(id || ':' || code || ':' || t || ':' || n || ':' || b, ' ' \
             ORDER BY id) FROM h1"
        ),
        "1:x1:2:30:104 2:x5:6:70:108 3:given:9:100:111"
    );
    assert_eq!(
        one(
            &mut s,
            "SELECT string_agg(column_name || '=' || column_default, ' ' ORDER BY ordinal_position) \
             FROM information_schema.columns WHERE table_name = 'h1'"
        ),
        "code=('x'::text || nextval('hs'::regclass)) t=nextval('hs'::regclass) \
         n=(nextval('hs'::regclass) * 10) b=(nextval('hs'::regclass) + 100)"
    );
    for sql in [
        "CREATE TABLE h2 (k text DEFAULT 'k-' || lpad(nextval('hs')::text, 4, '0'))",
        "INSERT INTO h2 DEFAULT VALUES",
        "ALTER TABLE h1 ADD COLUMN z text DEFAULT 'z' || nextval('hs')",
        "UPDATE h1 SET code = DEFAULT WHERE id = 3",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(one(&mut s, "SELECT k FROM h2"), "k-0012");
    assert_eq!(
        one(
            &mut s,
            "SELECT string_agg(id || ':' || z || ':' || code, ' ' ORDER BY id) FROM h1"
        ),
        "1:z13:x1 2:z14:x5 3:z15:x16"
    );
    for sql in [
        "INSERT INTO h2 VALUES (DEFAULT)",
        "CREATE TABLE h3 (a bigint DEFAULT nextval('hs'), b text DEFAULT 'c' || currval('hs'))",
        "INSERT INTO h3 DEFAULT VALUES",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        one(&mut s, "SELECT string_agg(k, ' ' ORDER BY k) FROM h2"),
        "k-0012 k-0017"
    );
    assert_eq!(one(&mut s, "SELECT a || ':' || b FROM h3"), "18:c18");
    let _ = child.kill();
}

/// A column numbered by a sequence and another column's default that
/// draws from it too take turns, left to right; they used to hand out
/// the same value.
#[test]
fn a_numbered_column_shares_its_sequence_with_a_default() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE SEQUENCE gs",
        "CREATE TABLE h4 (a bigint DEFAULT nextval('gs'), b text DEFAULT 'x' || nextval('gs'), \
         c bigint DEFAULT currval('gs'))",
        "INSERT INTO h4 DEFAULT VALUES",
        "INSERT INTO h4 DEFAULT VALUES",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        one(
            &mut s,
            "SELECT string_agg(a || '|' || b || '|' || c, ' ' ORDER BY a) FROM h4"
        ),
        "1|x2|2 3|x4|4"
    );
    assert_eq!(one(&mut s, "SELECT nextval('gs')"), "5");
    // a column that is not an integer is not numbered, but drawn for
    for sql in [
        "CREATE SEQUENCE ns",
        "CREATE TABLE h5 (m numeric DEFAULT nextval('ns'))",
        "INSERT INTO h5 DEFAULT VALUES",
        "INSERT INTO h5 DEFAULT VALUES",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        one(&mut s, "SELECT string_agg(m::text, ' ' ORDER BY m) FROM h5"),
        "1 2"
    );
    let _ = child.kill();
}
