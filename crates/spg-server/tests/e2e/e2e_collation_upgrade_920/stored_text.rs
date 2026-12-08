//! 9.2.0 — text SPG keeps with no mark of the release that stored it: a
//! materialized view's body, and a CHECK, DEFAULT, generated column,
//! index expression and predicate, policy and trigger WHEN.
//!
//! A release before this one resolved a `COLLATE` name under spellings
//! pg_collation does not list (`c`, `de_DE.utf8`); this one resolves a
//! client's names exactly, as PostgreSQL 18.6 does. Such a text an older
//! release stored still runs (REFRESH re-runs the body), and pg_dump reads
//! it with each name spelled as the pg_collation row it resolved to, so a
//! restore gets the same collations. Text this release stored passed exact
//! resolution and reads back unchanged.
//!
//! `stored-expressions` is what release 9.1.0 (`goliakk/spg:9.1.0`) left
//! after SIGKILL:
//!
//! ```text
//!   CREATE DOMAIN dmc AS text CHECK (VALUE COLLATE c <> 'bad')
//!   CREATE TABLE k(id int PRIMARY KEY, a text DEFAULT ('d' COLLATE c), b dmc,
//!     g text GENERATED ALWAYS AS (upper(a COLLATE c)) STORED,
//!     CONSTRAINT k_chk CHECK (a COLLATE c <> 'bad'))
//!   CREATE INDEX k_expr ON k (lower(a COLLATE c))
//!   CREATE INDEX k_part ON k (id) WHERE a COLLATE "de_DE.utf8" > 'a'
//!   CREATE TABLE log(a text);  CREATE FUNCTION tf() … INSERT INTO log VALUES (NEW.a)
//!   CREATE TRIGGER kt AFTER INSERT ON k FOR EACH ROW
//!     WHEN (NEW.a COLLATE c <> 'skip') EXECUTE FUNCTION tf()
//!   ALTER TABLE k ENABLE ROW LEVEL SECURITY
//!   CREATE POLICY pk ON k USING (a COLLATE c <> 'hidden')
//!   INSERT INTO k(id, a, b) VALUES (1, 'x', 'x'), (2, 'B', 'B'), (3, 'hidden', 'h')
//!   CREATE MATERIALIZED VIEW mv AS SELECT a COLLATE c AS a FROM k
//!   CREATE MATERIALIZED VIEW mv_de AS SELECT a FROM k ORDER BY a COLLATE "de_DE.utf8"
//!   CREATE MATERIALIZED VIEW mv_cat AS SELECT id, a COLLATE pg_catalog."de_DE.utf8" AS a FROM k
//!   CREATE COLLATION public.mc (locale = 'C')
//!   plpgsql functions f_pub, f_pcat, f_pmc: DECLARE x text COLLATE
//!     public.c / pg_catalog.c / public.mc := 'q'; RETURN x
//!     (9.1.0 accepted each and refused to run it)
//!   INSERT INTO k(id, a, b) VALUES (4, 'skip', 's'), (5, 'ä', 'ä');  INSERT INTO k(id) VALUES (6)
//! ```
//!
//! `wal` never checkpointed; `checkpoint` checkpointed before the last
//! two INSERTs.

use std::net::TcpStream;
use std::path::Path;

use crate::e2e_comments_920::copy_dir;
use crate::e2e_drop_column_920::err;
use crate::e2e_table_locks_920::{connect, ok, unique_dir};
use crate::e2e_wal_quarantine_visible_920::start_logged;

const CASES: [&str; 2] = ["wal", "checkpoint"];

fn fixture(case: &str) -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../xtests/upgrade-fixtures/stored-expressions")
        .join(case)
}

/// What the matviews hold after a REFRESH, what k holds, what a row the
/// CHECKs refuse draws, and what the policy lets a role see.
fn answers(s: &mut TcpStream) -> Vec<Vec<String>> {
    let mut out = Vec::new();
    for (mv, order) in [
        ("mv", " ORDER BY a COLLATE \"C\""),
        ("mv_de", ""),
        ("mv_cat", " ORDER BY a"),
    ] {
        ok(s, &format!("REFRESH MATERIALIZED VIEW {mv}"));
        out.push(ok(s, &format!("SELECT a FROM {mv}{order}")));
    }
    for sql in [
        "INSERT INTO k(id, a, b) VALUES (7, 'bad', 'q')",
        "INSERT INTO k(id, a, b) VALUES (8, 'q', 'bad')",
    ] {
        out.push(vec![err(s, sql)[..5].to_string()]);
    }
    // 9.1.0 stored upper('ä' COLLATE c) as 'Ä'; computed again under "C"
    // it is 'ä', as in PostgreSQL 18.6
    out.push(ok(s, "SELECT id, a, b, g FROM k WHERE id <> 5 ORDER BY id"));
    ok(s, "SET ROLE rr");
    out.push(ok(s, "SELECT a FROM k ORDER BY a COLLATE \"C\""));
    ok(s, "RESET ROLE");
    out
}

fn reader_role(s: &mut TcpStream) {
    ok(s, "CREATE ROLE rr LOGIN");
    ok(s, "GRANT SELECT ON k TO rr");
}

#[test]
fn an_older_release_matview_refreshes_and_its_stored_expressions_still_apply() {
    for case in CASES {
        let dir = unique_dir();
        copy_dir(&fixture(case), &dir);
        let log = dir.join("server.log");
        let (_guard, addr, _) = start_logged(&dir, &log, &[]);
        let text = std::fs::read_to_string(&log).unwrap();
        assert!(!text.contains("QUARANTINED"), "{case}: {text}");
        let mut s = connect(&addr);
        reader_role(&mut s);
        let all = ["B", "d", "hidden", "skip", "x", "ä"];
        let german = ["ä", "B", "d", "hidden", "skip", "x"];
        let got = answers(&mut s);
        let want: [&[&str]; 7] = [
            &all,
            &german,
            &german,
            &["23514"],
            &["23514"],
            &[
                "1|x|x|X",
                "2|B|B|B",
                "3|hidden|h|HIDDEN",
                "4|skip|s|SKIP",
                "6|d|NULL|D",
            ],
            &["B", "d", "skip", "x", "ä"],
        ];
        assert_eq!(got, want, "{case}");
        // the trigger's WHEN still skips 'skip'; the DEFAULT still fills 'd'
        ok(&mut s, "INSERT INTO k(id, a, b) VALUES (9, 'skip', 'q')");
        ok(&mut s, "INSERT INTO k(id, b) VALUES (10, 'q')");
        assert_eq!(
            ok(&mut s, "SELECT a FROM log ORDER BY a COLLATE \"C\""),
            ["B", "d", "d", "hidden", "x", "ä"],
            "{case}"
        );
        assert_eq!(
            ok(&mut s, "SELECT g FROM k WHERE id IN (5, 10) ORDER BY id"),
            ["Ä", "D"],
            "{case}"
        );
        // a declared collation keeps its schema: pg_catalog's resolves;
        // public has no `c`, as PostgreSQL 18.6 answers. 9.1.0 answered
        // CREATE COLLATION and made nothing, and its log replays to that, so
        // neither case has `mc`
        assert_eq!(ok(&mut s, "SELECT f_pcat()"), ["q"], "{case}");
        assert_eq!(
            err(&mut s, "SELECT f_pmc()"),
            "42704 collation \"public.mc\" for encoding \"UTF8\" does not exist",
            "{case}"
        );
        assert_eq!(
            err(&mut s, "SELECT f_pub()"),
            "42704 collation \"public.c\" for encoding \"UTF8\" does not exist",
            "{case}"
        );
    }
}

/// The statements pg_dump writes for those objects, from the catalog
/// functions it reads them with.
fn dumped(s: &mut TcpStream) -> Vec<String> {
    let one = |s: &mut TcpStream, sql: &str| ok(s, sql).remove(0);
    let def = |s: &mut TcpStream, con: &str| {
        one(
            s,
            &format!("SELECT pg_get_constraintdef(oid) FROM pg_constraint WHERE conname = '{con}'"),
        )
    };
    let expr = |s: &mut TcpStream, col: &str| {
        one(
            s,
            &format!(
                "SELECT pg_get_expr(d.adbin, d.adrelid) FROM pg_attrdef d JOIN pg_attribute a \
                 ON a.attrelid = d.adrelid AND a.attnum = d.adnum WHERE a.attname = '{col}'"
            ),
        )
    };
    let mut out = vec![
        format!(
            "CREATE DOMAIN dmc AS text CONSTRAINT dmc_check {}",
            def(s, "dmc_check")
        ),
        format!(
            "CREATE TABLE k(id int PRIMARY KEY, a text DEFAULT {}, b dmc, \
             g text GENERATED ALWAYS AS ({}) STORED, CONSTRAINT k_chk {})",
            expr(s, "a"),
            expr(s, "g"),
            def(s, "k_chk")
        ),
        "CREATE TABLE log(a text)".to_string(),
        "CREATE FUNCTION tf() RETURNS trigger LANGUAGE plpgsql AS \
         $$ BEGIN INSERT INTO log VALUES (NEW.a); RETURN NEW; END $$"
            .to_string(),
    ];
    for i in ["k_expr", "k_part"] {
        out.push(one(s, &format!("SELECT pg_get_indexdef('{i}'::regclass)")));
    }
    out.push(one(
        s,
        "SELECT pg_get_triggerdef(oid) FROM pg_trigger WHERE tgname = 'kt'",
    ));
    out.push("ALTER TABLE k ENABLE ROW LEVEL SECURITY".to_string());
    let qual = one(s, "SELECT pg_get_expr(polqual, polrelid) FROM pg_policy");
    out.push(format!("CREATE POLICY pk ON k USING ({qual})"));
    out.push(format!(
        "INSERT INTO k(id, a, b) VALUES {}",
        one(
            s,
            "SELECT string_agg(format('(%s, %L, %L)', id, a, b), ', ' ORDER BY id) FROM k"
        )
    ));
    for mv in ["mv", "mv_de", "mv_cat"] {
        let body = one(s, &format!("SELECT pg_get_viewdef('{mv}'::regclass)"));
        out.push(format!("CREATE MATERIALIZED VIEW {mv} AS{body}"));
    }
    out
}

#[test]
fn an_older_release_matview_and_stored_expressions_restore_from_their_dump() {
    for case in CASES {
        let dir = unique_dir();
        copy_dir(&fixture(case), &dir);
        let (_old, addr, _) = start_logged(&dir, &dir.join("server.log"), &[]);
        let mut s = connect(&addr);
        reader_role(&mut s);
        let ddl = dumped(&mut s);
        let before = answers(&mut s);
        // pg_matviews shows the body as pg_get_viewdef does
        assert_eq!(
            ok(
                &mut s,
                "SELECT definition FROM pg_matviews ORDER BY matviewname"
            ),
            ["mv", "mv_cat", "mv_de"].map(|m| {
                ok(&mut s, &format!("SELECT pg_get_viewdef('{m}'::regclass)")).remove(0)
            }),
            "{case}"
        );
        // the definitions read back for a matview this release made
        ok(
            &mut s,
            "CREATE MATERIALIZED VIEW mv_new AS SELECT a COLLATE \"C\" AS a FROM k",
        );
        assert_eq!(
            ok(&mut s, "SELECT pg_get_viewdef('mv_new'::regclass)"),
            [" SELECT (a COLLATE \"C\") AS a\n   FROM k;"],
            "{case}"
        );
        // a domain's VALUE under COLLATE, as PostgreSQL 18.6 prints it
        ok(
            &mut s,
            "CREATE DOMAIN d_new AS text CHECK (VALUE COLLATE \"C\" <> 'x')",
        );
        assert_eq!(
            ok(
                &mut s,
                "SELECT pg_get_constraintdef(oid) FROM pg_constraint WHERE conname = 'd_new_check'"
            ),
            ["CHECK (((VALUE COLLATE \"C\") <> 'x'::text))"],
            "{case}"
        );

        let fresh = unique_dir();
        std::fs::copy(dir.join("d.wal.collation"), fresh.join("d.wal.collation")).unwrap();
        let (_new, addr, _) = start_logged(&fresh, &fresh.join("server.log"), &[]);
        let mut r = connect(&addr);
        for sql in &ddl {
            ok(&mut r, sql);
        }
        reader_role(&mut r);
        // pg_dump sets an empty search_path before it hands a matview over
        ok(
            &mut r,
            "SELECT pg_catalog.set_config('search_path', '', false)",
        );
        // and only the owner hands it over, as on PostgreSQL 18.6
        ok(&mut r, "CREATE ROLE rx");
        ok(&mut r, "SET ROLE rx");
        assert_eq!(
            err(&mut r, "ALTER MATERIALIZED VIEW public.mv OWNER TO rx"),
            "42501 must be owner of materialized view mv",
            "{case}"
        );
        ok(&mut r, "RESET ROLE");
        ok(&mut r, "ALTER MATERIALIZED VIEW public.mv OWNER TO rr");
        ok(&mut r, "RESET search_path");
        assert_eq!(
            ok(
                &mut r,
                "SELECT matviewowner FROM pg_matviews WHERE matviewname = 'mv'"
            ),
            ["rr"],
            "{case}"
        );
        assert_eq!(answers(&mut r), before, "{case}: {ddl:#?}");
    }
}
