//! 9.2.0 — text search dictionaries made here, as on PostgreSQL 18.6. A
//! dictionary on the `simple` template (STOPWORDS, ACCEPT) or the
//! `snowball` one (LANGUAGE, STOPWORDS) is kept, listed in `pg_ts_dict`,
//! read by `ts_lexize` and `::regdictionary`, and mapped by a
//! configuration, where a dictionary that does not recognise a word hands
//! it to the next one; a stopword takes a position and a word no
//! dictionary recognises takes none. ALTER replaces or removes options,
//! DROP refuses to take a configuration along without CASCADE. SPG
//! accepted CREATE and made nothing.

use crate::e2e_collations_920::notices;
use crate::e2e_drop_column_920::{across_restarts, one, reconnect, start};
use crate::e2e_error_position_900::refused;
use crate::e2e_table_locks_920::{err_detail, ok, unique_dir};

#[test]
fn a_dictionary_is_made_used_listed_and_dropped() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    for sql in [
        "CREATE TEXT SEARCH DICTIONARY d1 (TEMPLATE = simple, STOPWORDS = english, ACCEPT = false)",
        "CREATE TEXT SEARCH DICTIONARY d2 (TEMPLATE = snowball, LANGUAGE = english)",
        "CREATE TEXT SEARCH DICTIONARY d3 (TEMPLATE = snowball, LANGUAGE = french, STOPWORDS = french)",
        "CREATE TEXT SEARCH DICTIONARY d4 (template = simple)",
        "CREATE TEXT SEARCH CONFIGURATION c1 (COPY = simple)",
        "ALTER TEXT SEARCH CONFIGURATION c1 ALTER MAPPING FOR asciiword WITH d1, d2",
    ] {
        ok(&mut s, sql);
    }
    let mut child = across_restarts(&dir, child, |s| {
        assert_eq!(
            one(
                s,
                "SELECT ts_lexize('d1','The'), ts_lexize('d1','Running'), \
                 ts_lexize('d2','Running'), ts_lexize('d2','the'), ts_lexize('d3','les'), \
                 ts_lexize('d3','maisons'), ts_lexize('d4','The')"
            ),
            "{}|NULL|{run}|{the}|{le}|{maison}|{the}"
        );
        assert_eq!(
            ok(
                s,
                "SELECT dictname, dictinitoption FROM pg_ts_dict \
                 WHERE dictname IN ('d1','d2','d3','d4') ORDER BY 1"
            ),
            [
                "d1|stopwords = 'english', accept = 'false'",
                "d2|language = 'english'",
                "d3|language = 'french', stopwords = 'french'",
                "d4|NULL"
            ]
        );
        assert_eq!(
            one(
                s,
                "SELECT to_tsvector('c1', 'The Running dogs'), to_tsquery('c1', 'Running & the')"
            ),
            "'dog':3 'run':2|'run'"
        );
    });
    let mut s = reconnect(&dir);
    // a word no dictionary in the chain recognises takes no position
    ok(
        &mut s,
        "CREATE TEXT SEARCH CONFIGURATION c3 (COPY = simple)",
    );
    ok(
        &mut s,
        "ALTER TEXT SEARCH CONFIGURATION c3 ALTER MAPPING FOR asciiword WITH d1",
    );
    assert_eq!(
        one(
            &mut s,
            "SELECT to_tsvector('c3', 'The 12 Running 34 dogs 56')"
        ),
        "'12':2 '34':3 '56':4"
    );
    // ALTER replaces an option, and one written alone is removed
    ok(
        &mut s,
        "ALTER TEXT SEARCH DICTIONARY d2 (LANGUAGE = french)",
    );
    ok(&mut s, "ALTER TEXT SEARCH DICTIONARY d1 (ACCEPT)");
    assert_eq!(
        one(
            &mut s,
            "SELECT ts_lexize('d2','maisons'), ts_lexize('d1','Running'), \
             (SELECT dictinitoption FROM pg_ts_dict WHERE dictname = 'd1')"
        ),
        "{maison}|{running}|stopwords = 'english'"
    );
    // another schema's is named with it
    ok(&mut s, "CREATE SCHEMA s2");
    ok(
        &mut s,
        "CREATE TEXT SEARCH DICTIONARY s2.dx (TEMPLATE = simple)",
    );
    let r = refused(&mut s, "SELECT 'dx'::regdictionary");
    assert_eq!(r.0, "42704");
    assert_eq!(
        one(
            &mut s,
            "SELECT 's2.dx'::regdictionary, ts_lexize('s2.dx', 'AB')"
        ),
        "s2.dx|{ab}"
    );
    let (e, detail) = err_detail(&mut s, "DROP TEXT SEARCH DICTIONARY d1");
    assert_eq!(
        e,
        "2BP01 cannot drop text search dictionary d1 because other objects depend on it"
    );
    assert_eq!(
        detail,
        "text search configuration c1 depends on text search dictionary d1\n\
         text search configuration c3 depends on text search dictionary d1"
    );
    ok(&mut s, "DROP TEXT SEARCH DICTIONARY d1 CASCADE");
    let r = refused(&mut s, "SELECT to_tsvector('c1', 'x')");
    assert_eq!(
        (r.0.as_str(), r.1.as_str()),
        ("42704", "text search configuration \"c1\" does not exist")
    );
    assert_eq!(
        notices(&mut s, "DROP TEXT SEARCH DICTIONARY IF EXISTS d1"),
        [(
            String::from("text search dictionary \"d1\" does not exist, skipping"),
            String::new()
        )]
    );
    child.kill().unwrap();
    child.wait().unwrap();
}

/// What `CREATE` and `DROP TEXT SEARCH DICTIONARY` refuse, as PostgreSQL
/// 18.6 does.
#[test]
fn a_dictionary_is_refused_as_pg_refuses_it() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    ok(
        &mut s,
        "CREATE TEXT SEARCH DICTIONARY mydict (TEMPLATE = simple)",
    );
    // the built-in templates and dictionaries carry PostgreSQL 18.6's oids
    assert_eq!(
        one(
            &mut s,
            "SELECT string_agg(oid || ':' || tmplname || ':' || tmplinit || ':' || tmpllexize, \
             ' ' ORDER BY oid) FROM pg_ts_template WHERE tmplname IN ('simple', 'snowball')"
        ),
        "3727:simple:dsimple_init:dsimple_lexize 13234:snowball:dsnowball_init:dsnowball_lexize"
    );
    assert_eq!(
        one(
            &mut s,
            "SELECT string_agg(oid || ':' || dicttemplate, ' ' ORDER BY oid) FROM pg_ts_dict \
             WHERE dictname IN ('simple', 'english_stem')"
        ),
        "3765:3727 13247:13234"
    );
    for (sql, code, message) in [
        (
            "CREATE TEXT SEARCH DICTIONARY mydict (TEMPLATE = simple)",
            "23505",
            "duplicate key value violates unique constraint \"pg_ts_dict_dictname_index\"",
        ),
        (
            "CREATE TEXT SEARCH DICTIONARY bad (TEMPLATE = nosuch)",
            "42704",
            "text search template \"nosuch\" does not exist",
        ),
        (
            "CREATE TEXT SEARCH DICTIONARY e1 (TEMPLATE = simple, FOO = bar)",
            "22023",
            "unrecognized simple dictionary parameter: \"foo\"",
        ),
        (
            "CREATE TEXT SEARCH DICTIONARY e2 (TEMPLATE = snowball)",
            "22023",
            "missing Language parameter",
        ),
        (
            "CREATE TEXT SEARCH DICTIONARY e3 (TEMPLATE = snowball, LANGUAGE = klingon)",
            "42704",
            "no Snowball stemmer available for language \"klingon\" and encoding \"UTF8\"",
        ),
        (
            "CREATE TEXT SEARCH DICTIONARY e4 (TEMPLATE = simple, STOPWORDS = klingon)",
            "F0000",
            "could not open stop-word file \
             \"/usr/share/postgresql/18/tsearch_data/klingon.stop\": No such file or directory",
        ),
        (
            "CREATE TEXT SEARCH DICTIONARY e5 (STOPWORDS = english)",
            "42P17",
            "text search template is required",
        ),
        (
            "CREATE TEXT SEARCH DICTIONARY e6 (TEMPLATE = simple, ACCEPT = maybe)",
            "42601",
            "accept requires a Boolean value",
        ),
        (
            "DROP TEXT SEARCH DICTIONARY simple",
            "2BP01",
            "cannot drop text search dictionary simple because it is required by the database system",
        ),
        (
            "ALTER TEXT SEARCH DICTIONARY nosuch (ACCEPT = true)",
            "42704",
            "text search dictionary \"nosuch\" does not exist",
        ),
    ] {
        let r = refused(&mut s, sql);
        assert_eq!((r.0.as_str(), r.1.as_str()), (code, message), "{sql}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}
