//! 9.2.0 — text search configurations are catalog objects.
//!
//! `CREATE TEXT SEARCH CONFIGURATION` reported success and made nothing;
//! `to_tsvector('myc', …)` then said the configuration does not exist,
//! `ALTER … MAPPING` did nothing, and a name no configuration has was read
//! as `english` by `ts_rewrite` and the tsquery operators. Expected values
//! are PostgreSQL 18.6's for the same statements.

use crate::e2e_collations_920::{notices, start_locale};
use crate::e2e_drop_column_920::{across_restarts, err, one};
use crate::e2e_error_position_900::{field, open, query};
use crate::e2e_table_locks_920::{connect, ok, unique_dir};

#[test]
fn a_configuration_is_made_used_and_kept() {
    let dir = unique_dir();
    let (child, addr) = start_locale(&dir);
    let mut s = connect(&addr);
    for sql in [
        "CREATE SCHEMA s1",
        "CREATE TEXT SEARCH CONFIGURATION myc (COPY = english)",
        "CREATE TEXT SEARCH CONFIGURATION mys (PARSER = default)",
        "CREATE TEXT SEARCH CONFIGURATION s1.hid (COPY = pg_catalog.simple)",
        "CREATE TEXT SEARCH CONFIGURATION c6 (parser = pg_catalog.default)",
        "ALTER TEXT SEARCH CONFIGURATION mys ADD MAPPING FOR asciiword, word WITH simple",
        "ALTER TEXT SEARCH CONFIGURATION mys ALTER MAPPING FOR asciiword WITH english_stem, simple",
        "ALTER TEXT SEARCH CONFIGURATION mys ALTER MAPPING FOR int, uint WITH english_stem",
        "ALTER TEXT SEARCH CONFIGURATION mys ALTER MAPPING FOR word REPLACE simple WITH german_stem",
        "ALTER TEXT SEARCH CONFIGURATION mys DROP MAPPING FOR int",
        "CREATE TEXT SEARCH CONFIGURATION cc (COPY = mys)",
        "ALTER TEXT SEARCH CONFIGURATION myc RENAME TO myc2",
        "ALTER TEXT SEARCH CONFIGURATION myc2 SET SCHEMA s1",
        "COMMENT ON TEXT SEARCH CONFIGURATION mys IS 'my config'",
        "CREATE TEXT SEARCH CONFIGURATION public.english (COPY = simple)",
        "CREATE TABLE d (t text)",
        "INSERT INTO d VALUES ('The running dogs 42'), ('cats'), ('a dog')",
        "CREATE INDEX d_i ON d USING gin (to_tsvector('mys', t))",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        notices(
            &mut s,
            "ALTER TEXT SEARCH CONFIGURATION mys DROP MAPPING IF EXISTS FOR int"
        ),
        [(
            String::from("mapping for token type \"int\" does not exist, skipping"),
            String::new()
        )]
    );
    let mut child = across_restarts(&dir, child, |s| {
        ok(s, "INSERT INTO d VALUES ('more dogs')");
        for (sql, want) in [
            (
                "SELECT string_agg(cfgname || ':' || cfgnamespace::regnamespace || ':' || \
                 cfgparser, ' ' ORDER BY cfgname) FROM pg_ts_config WHERE oid >= 16384",
                "c6:public:3722 cc:public:3722 english:public:3722 hid:s1:3722 myc2:s1:3722 mys:public:3722",
            ),
            (
                "SELECT string_agg(maptokentype || '.' || mapseqno || '=' || \
                 mapdict::regdictionary, ' ' ORDER BY maptokentype, mapseqno) \
                 FROM pg_ts_config_map WHERE mapcfg = 'mys'::regconfig",
                "1.1=english_stem 1.2=simple 2.1=german_stem 22.1=english_stem",
            ),
            (
                "SELECT count(*) FROM pg_ts_config_map WHERE mapcfg = 's1.myc2'::regconfig",
                "19",
            ),
            (
                "SELECT to_tsvector('mys', 'The running dogs 42 Häuser'), \
                 to_tsvector('s1.myc2', 'The running dogs'), \
                 to_tsvector('s1.hid', 'The Dogs'), to_tsvector('c6', 'x')",
                "'42':4 'dog':3 'haus':5 'run':2|'dog':3 'run':2|'dogs':2 'the':1|",
            ),
            (
                "SELECT 'mys'::regconfig, 's1.hid'::regconfig, 's1.myc2'::regconfig::text, \
                 'english'::regconfig",
                "mys|s1.hid|s1.myc2|english",
            ),
            (
                "SELECT to_tsquery('mys', 'The & running'), \
                 plainto_tsquery('s1.myc2', 'the running dogs')",
                "'run'|'run' & 'dog'",
            ),
            // `pg_catalog` comes first on the path
            (
                "SELECT to_tsvector('english', 'dogs'), to_tsvector('public.english', 'dogs'), \
                 'public.english'::regconfig, 'english'::regconfig",
                "'dog':1|'dogs':1|public.english|english",
            ),
            (
                "SELECT jsonb_to_tsvector('mys', '{\"a\":\"Häuser\"}', '\"string\"'), \
                 json_to_tsvector('mys', '{\"a\":\"Häuser\"}', '\"string\"'), \
                 ts_headline('mys', 'The running dogs', to_tsquery('mys', 'dogs'))",
                "'haus':1|'haus':1|The running <b>dogs</b>",
            ),
            (
                "SELECT to_tsvector('cc', 'The running dogs 42 Häuser'), \
                 (SELECT count(*) FROM pg_ts_config_map WHERE mapcfg = 'cc'::regconfig)",
                "'42':4 'dog':3 'haus':5 'run':2|4",
            ),
            (
                "SELECT phraseto_tsquery('mys', 'the dogs ran'), \
                 websearch_to_tsquery('mys', 'the \"running dogs\" -cats')",
                "'dog' <-> 'ran'|'run' <-> 'dog' & !'cat'",
            ),
            (
                "SELECT obj_description('mys'::regconfig, 'pg_ts_config')",
                "my config",
            ),
            (
                "SELECT alias, dictionaries, dictionary, lexemes FROM ts_debug('mys', 'The')",
                "asciiword|{english_stem,simple}|english_stem|{}",
            ),
        ] {
            assert_eq!(one(s, sql), want, "{sql}");
        }
        // PG's 2 plus the row this pass added, through the index
        let dogs = one(
            s,
            "SELECT count(*) FROM d WHERE to_tsvector('mys', t) @@ to_tsquery('mys', 'dogs')",
        );
        let added = one(s, "SELECT count(*) FROM d WHERE t = 'more dogs'");
        assert_eq!(
            dogs.parse::<i32>().unwrap(),
            2 + added.parse::<i32>().unwrap()
        );
    });
    let mut s = connect(&std::fs::read_to_string(dir.join("addr")).unwrap());
    for (sql, want) in [
        ("SET default_text_search_config = 'mys'", ""),
        ("SHOW default_text_search_config", "public.mys"),
        // text is tsquery input: no configuration stems it
        (
            "SELECT ts_rewrite('dogs', 'dogs', 'cats'), tsquery_and('a & dogs', 'cats')",
            "'cats'|'a' & 'dogs' & 'cats'",
        ),
        (
            "SELECT get_current_ts_config(), pg_typeof(get_current_ts_config()), \
             to_tsvector('Running dogs')",
            "mys|regconfig|'dog':2 'run':1",
        ),
        ("SET default_text_search_config = 'simple'", ""),
        ("SHOW default_text_search_config", "pg_catalog.simple"),
    ] {
        assert_eq!(one(&mut s, sql), want, "{sql}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn a_configuration_is_refused_as_postgresql_refuses_it() {
    let dir = unique_dir();
    let (mut child, addr) = start_locale(&dir);
    let mut s = connect(&addr);
    for sql in [
        "CREATE SCHEMA s1",
        "CREATE TEXT SEARCH CONFIGURATION myc (COPY = english)",
        "CREATE TEXT SEARCH CONFIGURATION mys (PARSER = default)",
        "CREATE TEXT SEARCH CONFIGURATION s1.myc3 (COPY = myc)",
        "ALTER TEXT SEARCH CONFIGURATION mys ADD MAPPING FOR asciiword WITH simple",
    ] {
        ok(&mut s, sql);
    }
    let oid = one(&mut s, "SELECT 'mys'::regconfig::oid");
    for (sql, want) in [
        (
            "CREATE TEXT SEARCH CONFIGURATION myc (COPY = english)",
            "23505 duplicate key value violates unique constraint \"pg_ts_config_cfgname_index\"",
        ),
        (
            "CREATE TEXT SEARCH CONFIGURATION bad1 (COPY = nosuch)",
            "42704 text search configuration \"nosuch\" does not exist",
        ),
        (
            "CREATE TEXT SEARCH CONFIGURATION bad2 (PARSER = nosuch)",
            "42704 text search parser \"nosuch\" does not exist",
        ),
        (
            "CREATE TEXT SEARCH CONFIGURATION bad3 (FOO = bar)",
            "42601 text search configuration parameter \"foo\" not recognized",
        ),
        (
            "CREATE TEXT SEARCH CONFIGURATION bad4 (PARSER = default, COPY = english)",
            "42601 cannot specify both PARSER and COPY options",
        ),
        (
            "CREATE TEXT SEARCH CONFIGURATION nosch.c (PARSER = default)",
            "3F000 schema \"nosch\" does not exist",
        ),
        (
            "ALTER TEXT SEARCH CONFIGURATION mys ADD MAPPING FOR asciiword WITH english_stem",
            "23505 duplicate key value violates unique constraint \"pg_ts_config_map_index\"",
        ),
        (
            "ALTER TEXT SEARCH CONFIGURATION mys DROP MAPPING FOR word",
            "42704 mapping for token type \"word\" does not exist",
        ),
        (
            "ALTER TEXT SEARCH CONFIGURATION mys DROP MAPPING IF EXISTS FOR nosuchtoken",
            "22023 token type \"nosuchtoken\" does not exist",
        ),
        (
            "ALTER TEXT SEARCH CONFIGURATION mys ADD MAPPING FOR \"Blank\" WITH simple",
            "22023 token type \"Blank\" does not exist",
        ),
        (
            "ALTER TEXT SEARCH CONFIGURATION mys ADD MAPPING FOR email WITH nosuchdict",
            "42704 text search dictionary \"nosuchdict\" does not exist",
        ),
        (
            "ALTER TEXT SEARCH CONFIGURATION mys ALTER MAPPING REPLACE nosuchdict WITH simple",
            "42704 text search dictionary \"nosuchdict\" does not exist",
        ),
        (
            "ALTER TEXT SEARCH CONFIGURATION myc RENAME TO mys",
            "42710 text search configuration \"mys\" already exists in schema \"public\"",
        ),
        (
            "ALTER TEXT SEARCH CONFIGURATION myc RENAME TO myc",
            "42710 text search configuration \"myc\" already exists in schema \"public\"",
        ),
        (
            "ALTER TEXT SEARCH CONFIGURATION myc SET SCHEMA nosch",
            "3F000 schema \"nosch\" does not exist",
        ),
        (
            "ALTER TEXT SEARCH CONFIGURATION myc OWNER TO nosuchrole",
            "42704 role \"nosuchrole\" does not exist",
        ),
        (
            "ALTER TEXT SEARCH CONFIGURATION nosuch RENAME TO x",
            "42704 text search configuration \"nosuch\" does not exist",
        ),
        (
            "COMMENT ON TEXT SEARCH CONFIGURATION nosuch IS 'x'",
            "42704 text search configuration \"nosuch\" does not exist",
        ),
        (
            "DROP TEXT SEARCH CONFIGURATION nosuch",
            "42704 text search configuration \"nosuch\" does not exist",
        ),
        (
            "SELECT to_tsvector('nosuch', 'x')",
            "42704 text search configuration \"nosuch\" does not exist",
        ),
        (
            "SELECT to_tsvector('nosch.x', 'x')",
            "42704 text search configuration \"nosch.x\" does not exist",
        ),
        (
            "SELECT 's1.nosuch'::regconfig",
            "42704 text search configuration \"s1.nosuch\" does not exist",
        ),
        (
            "SET default_text_search_config = 'nosuch'",
            "22023 invalid value for parameter \"default_text_search_config\": \"nosuch\"",
        ),
    ] {
        assert_eq!(err(&mut s, sql), want, "{sql}");
    }
    // the DETAIL of the two unique-index refusals
    for (sql, detail) in [
        (
            "CREATE TEXT SEARCH CONFIGURATION myc (COPY = english)",
            String::from("Key (cfgname, cfgnamespace)=(myc, 2200) already exists."),
        ),
        (
            "ALTER TEXT SEARCH CONFIGURATION mys ADD MAPPING FOR asciiword WITH english_stem",
            format!("Key (mapcfg, maptokentype, mapseqno)=({oid}, 1, 1) already exists."),
        ),
    ] {
        let msgs = query(&mut s, sql);
        let e = msgs.iter().find(|m| m.ty == b'E').expect("refused");
        assert_eq!(field(&e.body, b'D'), Some(detail), "{sql}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn a_drop_takes_what_reads_the_configuration_and_says_so() {
    let dir = unique_dir();
    let (mut child, addr) = start_locale(&dir);
    let mut s = open(&addr);
    for sql in [
        "CREATE SCHEMA s1",
        "CREATE TEXT SEARCH CONFIGURATION mys (PARSER = default)",
        "CREATE TEXT SEARCH CONFIGURATION s1.hid (COPY = simple)",
        "CREATE TEXT SEARCH CONFIGURATION s1.hid2 (COPY = simple)",
        "CREATE TEXT SEARCH CONFIGURATION c3 (COPY = simple)",
        "CREATE TABLE d (t text)",
        "CREATE INDEX d_i ON d USING gin (to_tsvector('mys', t))",
        "CREATE VIEW v AS SELECT to_tsvector('s1.hid', t) FROM d",
        "CREATE VIEW v2 AS SELECT to_tsvector(t::regconfig, t) FROM d",
    ] {
        notices(&mut s, sql);
    }
    for (sql, detail) in [
        (
            "DROP TEXT SEARCH CONFIGURATION mys",
            "index d_i depends on text search configuration mys",
        ),
        (
            "DROP TEXT SEARCH CONFIGURATION s1.hid",
            "view v depends on text search configuration s1.hid",
        ),
    ] {
        let msgs = query(&mut s, sql);
        let e = msgs.iter().find(|m| m.ty == b'E').expect("refused");
        let get = |c| field(&e.body, c).unwrap_or_default();
        assert_eq!(get(b'C'), "2BP01", "{sql}");
        assert_eq!(get(b'D'), detail, "{sql}");
    }
    let skipped: Vec<String> = notices(
        &mut s,
        "DROP TEXT SEARCH CONFIGURATION IF EXISTS nosuch, s1.nosuch",
    )
    .into_iter()
    .map(|(m, _)| m)
    .collect();
    assert_eq!(
        skipped,
        [
            "text search configuration \"nosuch\" does not exist, skipping",
            "text search configuration \"s1.nosuch\" does not exist, skipping",
        ]
    );
    let cascade = |s: &mut _, sql| {
        notices(s, sql)
            .into_iter()
            .map(|(m, _)| m)
            .collect::<Vec<_>>()
    };
    assert_eq!(
        cascade(&mut s, "DROP TEXT SEARCH CONFIGURATION mys CASCADE"),
        ["drop cascades to index d_i"]
    );
    assert_eq!(
        cascade(&mut s, "DROP TEXT SEARCH CONFIGURATION s1.hid CASCADE"),
        ["drop cascades to view v"]
    );
    assert_eq!(
        notices(&mut s, "DROP TEXT SEARCH CONFIGURATION c3, c3").len(),
        0
    );
    let msgs = query(&mut s, "DROP SCHEMA s1");
    let e = msgs.iter().find(|m| m.ty == b'E').expect("refused");
    assert_eq!(
        field(&e.body, b'D').as_deref(),
        Some("text search configuration s1.hid2 depends on schema s1")
    );
    assert_eq!(
        cascade(&mut s, "DROP SCHEMA s1 CASCADE"),
        ["drop cascades to text search configuration s1.hid2"]
    );
    let mut s = connect(&addr);
    assert_eq!(
        one(
            &mut s,
            "SELECT (SELECT count(*) FROM pg_ts_config WHERE oid >= 16384), \
             (SELECT count(*) FROM pg_class WHERE relname IN ('d_i', 'v', 'v2'))"
        ),
        "0|1"
    );
    child.kill().unwrap();
    child.wait().unwrap();
}
