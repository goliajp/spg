//! 9.2.0 — upper, lower and initcap map one character at a time, as
//! PostgreSQL 18.6 does under its default (libc) collation: a character
//! whose case form is several characters keeps itself in upper case and
//! takes the first in lower case. SPG answered `STRASSE` for
//! `upper('straße')`. And round() of a float keeps a zero's sign, as rint
//! does. Expected values are PostgreSQL 18.6's.

use spg_embedded::Database;
use spg_storage::Value;

#[test]
fn case_maps_one_character_at_a_time() {
    let mut db = Database::open_in_memory();
    // measured in PostgreSQL's en_US.utf8 database; one created under C
    // changes the case of ASCII letters alone
    db.execute("CREATE DATABASE d LC_COLLATE 'en_US.utf8'")
        .unwrap();
    let mut wrong = Vec::new();
    for (sql, want) in [
        (
            "SELECT upper('straße') || '|' || lower('İ') || '|' || upper('ŉ') || '|' || upper('ǆ')",
            "STRAßE|i|ŉ|Ǆ",
        ),
        (
            "SELECT initcap('ßa ǆb') || '|' || lower('ẞ') || '|' || upper('ﬁ') || '|' || lower('ΑΣ')",
            "ßa Ǆb|ß|ﬁ|ασ",
        ),
        (
            "SELECT round(-0.5::float8)::text || '|' || round(-0.4::float8)::text || '|' || round(2.5::float8)::text",
            "-0|-0|2",
        ),
    ] {
        let got = db.query(sql).map(|r| r[0][0].clone());
        if got.as_ref().ok() != Some(&Value::text(want)) {
            wrong.push(format!("{sql}: {got:?}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}
