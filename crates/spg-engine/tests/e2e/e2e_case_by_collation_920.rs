//! `upper`, `lower`, `initcap` and `casefold` map case by the collation
//! of their argument: an ICU collation and `pg_unicode_fast` by Unicode's
//! full rules (`ß` is `SS`, a final sigma is `ς`, a word starts in
//! titlecase, Turkish pairs the dotted and dotless i), an ICU collation
//! finding words by Unicode's word boundaries; the others one character
//! for one. Every expected value is PostgreSQL 18.6's.

use spg_engine::{Engine, QueryResult};

fn one(e: &mut Engine, sql: &str) -> String {
    match e.execute(sql).unwrap_or_else(|err| panic!("{sql}: {err}")) {
        QueryResult::Rows { rows, .. } => rows[0]
            .values
            .iter()
            .map(spg_engine::eval::value_to_text)
            .collect::<Vec<_>>()
            .join("|"),
        other => panic!("{sql}: {other:?}"),
    }
}

#[test]
fn case_follows_the_collation_of_the_argument() {
    let mut e = Engine::new();
    // measured in an en_US.utf8 database: under C an uncollated value maps
    // ASCII letters alone
    e.set_database_collation("en_US.utf8").unwrap();
    for sql in [
        "create table ict (a text collate \"und-x-icu\", b text collate \"tr-x-icu\", c text)",
        "insert into ict values ('straße', 'istanbul', 'straße')",
        "create collation myicu (provider = icu, locale = 'tr-TR')",
    ] {
        e.execute(sql).unwrap();
    }
    for (sql, want) in [
        (
            "select casefold('Straße' collate \"und-x-icu\"), casefold('ΣΟΦΟΣ' collate \"und-x-icu\"), casefold('İ' collate \"und-x-icu\"), casefold('ﬁ' collate \"und-x-icu\"), casefold('I' collate \"tr-x-icu\"), casefold('İ' collate \"tr-x-icu\"), casefold('Straße' collate pg_unicode_fast);",
            "strasse|σοφοσ|i̇|fi|ı|i|strasse",
        ),
        (
            "select upper('i' collate \"tr-x-icu\"), lower('I' collate \"tr-x-icu\"), lower('İ' collate \"tr-x-icu\"), upper('ı' collate \"tr-x-icu\"), upper('i' collate \"az-x-icu\"), upper('i' collate \"tr-TR-x-icu\"), lower('I' collate \"und-x-icu\");",
            "İ|ı|i|I|İ|İ|i",
        ),
        (
            "select initcap('ǆemal straße ﬁsh' collate \"und-x-icu\"), initcap('o''neil x2y a.b c:d e,f 3.5x' collate \"und-x-icu\"), initcap('ıi istanbul' collate \"tr-x-icu\"), initcap('ǆemal o''neil' collate pg_unicode_fast), initcap('ǆemal o''neil'), initcap('hello_world foo-bar' collate \"und-x-icu\");",
            "ǅemal Straße Fish|O'neil X2y A.b C:D E,F 3.5x|Ii İstanbul|ǅemal O'Neil|Ǆemal O'Neil|Hello_world Foo-Bar",
        ),
        (
            "select upper('ŉ' collate \"und-x-icu\"), upper('ΐ' collate \"und-x-icu\"), lower('ΑΣ Σ ΑΣΑ' collate \"und-x-icu\"), upper('ᾳ' collate \"und-x-icu\"), initcap('ᾳb' collate \"und-x-icu\");",
            "ʼN|Ι\u{308}\u{301}|ας σ ασα|ΑΙ|ᾼb",
        ),
        (
            "select upper(a), upper(b), upper(c), upper(a || c), upper(c collate \"und-x-icu\"), lower(upper(a)), initcap(b) from ict;",
            "STRASSE|İSTANBUL|STRAßE|STRASSESTRASSE|STRASSE|strasse|İstanbul",
        ),
        (
            "select upper('straße' collate \"unicode\"), upper('straße' collate pg_unicode_fast), upper('straße' collate pg_c_utf8), lower('ΣΑΣ' collate pg_unicode_fast), upper('straße'), upper('straße' collate \"C\");",
            "STRASSE|STRASSE|STRAßE|σας|STRAßE|STRAßE",
        ),
        (
            "select upper('istraße' collate myicu), initcap('ıi' collate myicu);",
            "İSTRASSE|Ii",
        ),
    ] {
        assert_eq!(one(&mut e, sql), want, "{sql}");
    }
}

#[test]
fn e2e_ilike_case_folding_920() {
    let mut engine = Engine::new();
    engine.set_database_collation("en_US.utf8").unwrap();
    for (sql, expected) in [
        (
            "SELECT 'İ' ILIKE 'i', 'I' ILIKE 'ı', 'ÄB' ILIKE 'äb', 'ß' ILIKE 'SS'",
            "true|false|true|false",
        ),
        (
            "SELECT 'İ' COLLATE \"C\" ILIKE 'i', 'İ' COLLATE pg_unicode_fast ILIKE 'i', 'İ' COLLATE \"unicode\" ILIKE 'i', 'İ' COLLATE \"tr-x-icu\" ILIKE 'i'",
            "false|false|false|true",
        ),
    ] {
        assert_eq!(one(&mut engine, sql), expected, "{sql}");
    }
    engine
        .execute("CREATE TABLE words (word text, pattern text)")
        .unwrap();
    engine
        .execute("INSERT INTO words VALUES ('İ', 'i'), ('ÄİB', '%i%')")
        .unwrap();
    assert_eq!(
        one(
            &mut engine,
            "SELECT count(*) FROM words WHERE word ILIKE 'i'"
        ),
        "1"
    );
    assert_eq!(
        one(
            &mut engine,
            "SELECT count(*) FROM words WHERE word ILIKE '%i%'"
        ),
        "2"
    );
    assert_eq!(
        one(
            &mut engine,
            "SELECT count(*) FROM words WHERE word ILIKE pattern"
        ),
        "2"
    );
}
