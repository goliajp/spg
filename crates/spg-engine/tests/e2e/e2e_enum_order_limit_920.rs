//! An enum sorts by its declaration order under `ORDER BY … LIMIT` too.
//! Two shortcuts sorted by the label's text instead: walking a B-tree on
//! the column, whose keys are the labels' bytes, and the bounded top-N of
//! a two-table join, which rebuilt the joined columns from name and type
//! and so forgot the column was an enum. The rows expected below are
//! PostgreSQL 18.6's.

use spg_engine::{CancelToken, Engine, QueryResult, StreamItem};

fn ok(e: &mut Engine, sql: &str) {
    e.execute(sql)
        .unwrap_or_else(|err| panic!("{sql}: {err:?}"));
}

fn executed(e: &mut Engine, sql: &str) -> String {
    match e
        .execute(sql)
        .unwrap_or_else(|err| panic!("{sql}: {err:?}"))
    {
        QueryResult::Rows { rows, .. } => rows
            .iter()
            .map(|r| spg_engine::eval::value_to_text(&r.values[0]))
            .collect::<Vec<_>>()
            .join(","),
        other => panic!("{sql}: {other:?}"),
    }
}

fn streamed(e: &Engine, sql: &str) -> String {
    let mut out: Vec<String> = Vec::new();
    e.execute_readonly_select_streaming(sql, CancelToken::none(), |item| {
        if let StreamItem::Row(cells) = item {
            out.push(spg_engine::eval::value_to_text(
                cells.get(0).expect("a first cell"),
            ));
        }
        Ok(())
    })
    .unwrap_or_else(|err| panic!("{sql}: {err:?}"));
    out.join(",")
}

/// Labels whose text order is not their declared order.
fn fixture(indexed: bool) -> Engine {
    let mut e = Engine::new();
    ok(
        &mut e,
        "CREATE TYPE mood AS ENUM ('sad', 'ok', 'happy', 'aaa')",
    );
    ok(&mut e, "CREATE TABLE em (id int PRIMARY KEY, m mood)");
    ok(
        &mut e,
        "INSERT INTO em SELECT g, (ARRAY['sad', 'ok', 'happy', 'aaa'])[1 + g % 4]::mood \
         FROM generate_series(1, 40) g",
    );
    ok(&mut e, "CREATE TABLE eo (k int)");
    ok(&mut e, "INSERT INTO eo SELECT generate_series(1, 40)");
    if indexed {
        ok(&mut e, "CREATE INDEX em_m ON em (m)");
    }
    e
}

#[test]
fn an_indexed_enum_column_walks_in_declaration_order() {
    let mut e = fixture(true);
    for (sql, want) in [
        ("SELECT m FROM em ORDER BY m LIMIT 3", "sad,sad,sad"),
        ("SELECT m FROM em ORDER BY m DESC LIMIT 2", "aaa,aaa"),
        (
            "SELECT m FROM em WHERE m > 'ok' ORDER BY m LIMIT 5",
            "happy,happy,happy,happy,happy",
        ),
        (
            "SELECT m FROM em WHERE m >= 'happy' ORDER BY m DESC LIMIT 3",
            "aaa,aaa,aaa",
        ),
        (
            "SELECT m FROM em WHERE m < 'happy' ORDER BY m LIMIT 3",
            "sad,sad,sad",
        ),
    ] {
        assert_eq!(streamed(&e, sql), want, "{sql}");
        assert_eq!(executed(&mut e, sql), want, "{sql}");
    }
}

#[test]
fn a_joined_enum_column_keeps_its_order_under_a_limit() {
    for indexed in [false, true] {
        let mut e = fixture(indexed);
        for (sql, want) in [
            (
                "SELECT em.m FROM em JOIN eo ON eo.k = em.id ORDER BY em.m LIMIT 3",
                "sad,sad,sad",
            ),
            (
                "SELECT em.m FROM em JOIN eo ON eo.k = em.id ORDER BY em.m DESC LIMIT 3",
                "aaa,aaa,aaa",
            ),
        ] {
            assert_eq!(executed(&mut e, sql), want, "{sql} indexed={indexed}");
        }
    }
}

#[test]
fn an_enum_key_column_of_a_composite_walks_in_declaration_order() {
    let mut e = fixture(false);
    ok(
        &mut e,
        "CREATE TABLE em3 (id int PRIMARY KEY, g int NOT NULL, m mood NOT NULL)",
    );
    ok(
        &mut e,
        "INSERT INTO em3 SELECT i, i % 2, (ARRAY['sad', 'ok', 'happy', 'aaa'])[1 + i % 4]::mood \
         FROM generate_series(1, 40) i",
    );
    ok(&mut e, "CREATE INDEX em3_gm ON em3 (g, m)");
    for (sql, want) in [
        ("SELECT m FROM em3 ORDER BY g, m LIMIT 3", "sad,sad,sad"),
        (
            "SELECT m FROM em3 ORDER BY g DESC, m DESC LIMIT 3",
            "aaa,aaa,aaa",
        ),
        (
            "SELECT m FROM em3 WHERE g = 1 ORDER BY m LIMIT 3",
            "ok,ok,ok",
        ),
        (
            "SELECT m FROM em3 WHERE g = 0 ORDER BY m DESC LIMIT 2",
            "happy,happy",
        ),
    ] {
        assert_eq!(streamed(&e, sql), want, "{sql}");
        assert_eq!(executed(&mut e, sql), want, "{sql}");
    }
}
