//! 9.2.0 — the extended protocol's parameterless SELECT entry
//! (`execute_prepared_select_streaming`) checks privileges before its
//! streaming shortcut reads a row, and a plain projection still takes
//! that shortcut afterwards. The shortcut never reaches the
//! materialising planner, so an error injected at the planner's first
//! row fetch tells the two apart: a statement that streams answers, one
//! that materialises fails.

use spg_engine::{CancelToken, Engine, EngineError, StreamItem};

fn ok(e: &mut Engine, sql: &str) {
    e.execute(sql).unwrap_or_else(|err| panic!("{sql}: {err}"));
}

fn streamed(e: &mut Engine, sql: &str) -> Result<usize, EngineError> {
    let stmt = e.prepare_select_streaming(sql).unwrap().stmt;
    let mut rows = 0;
    // this entry point does not enter the engine's injection scope itself
    let _scope = e.enter_injection_scope();
    e.execute_prepared_select_streaming(&stmt, CancelToken::none(), |item| {
        if matches!(item, StreamItem::Row(_)) {
            rows += 1;
        }
        Ok(())
    })?;
    Ok(rows)
}

#[test]
fn a_streamed_select_is_gated_and_still_streams() {
    let mut e = Engine::new();
    for sql in [
        "CREATE TABLE t (a int, b int)",
        "INSERT INTO t VALUES (1, 10), (2, 20)",
        "CREATE TABLE hidden (a int)",
        "INSERT INTO hidden VALUES (7)",
        "CREATE ROLE alice",
        "GRANT SELECT ON t TO alice",
        "SELECT spg_injection_attach('planner_first_row_fetch', 'error:materialised')",
        "SET ROLE alice",
    ] {
        ok(&mut e, sql);
    }
    let err = streamed(&mut e, "SELECT a FROM hidden").expect_err("no privilege on hidden");
    assert!(
        format!("{err}").contains("permission denied for table hidden"),
        "{err}"
    );
    // the probe can fail: ORDER BY materialises by construction
    assert!(streamed(&mut e, "SELECT a FROM t ORDER BY a").is_err());
    assert_eq!(streamed(&mut e, "SELECT a FROM t").unwrap(), 2);
    assert_eq!(
        streamed(&mut e, "SELECT a, b FROM t WHERE a > 1").unwrap(),
        1
    );
}

// this entry has no panic boundary, so the injected planner error
// arrives as a panic: caught here and read as a failure
fn streamed_text(e: &mut Engine, sql: &str) -> Result<usize, String> {
    let _scope = e.enter_injection_scope();
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let mut rows = 0;
        e.execute_readonly_select_streaming(sql, CancelToken::none(), |item| {
            if matches!(item, StreamItem::Row(_)) {
                rows += 1;
            }
            Ok(())
        })
        .map(|_| rows)
        .map_err(|err| err.to_string())
    }))
    .unwrap_or_else(|_| Err("panicked in the materialising planner".into()))
}

// the text entry an embedder calls directly: the same gate before the
// same shortcut
#[test]
fn the_text_streaming_entry_is_gated_and_still_streams() {
    let mut e = Engine::new();
    for sql in [
        "CREATE TABLE t (a int, b int)",
        "INSERT INTO t VALUES (1, 10), (2, 20)",
        "CREATE TABLE hidden (a int)",
        "INSERT INTO hidden VALUES (1)",
        "CREATE TABLE c (a int, b int)",
        "INSERT INTO c VALUES (1, 30)",
        "CREATE ROLE alice",
        "GRANT SELECT ON t TO alice",
        "GRANT SELECT (a) ON c TO alice",
        "SELECT spg_injection_attach('planner_first_row_fetch', 'error:materialised')",
        "SET ROLE alice",
    ] {
        ok(&mut e, sql);
    }
    for (sql, table) in [
        ("SELECT a FROM hidden", "hidden"),
        ("SELECT b FROM c", "c"),
        ("SELECT * FROM c", "c"),
        ("SELECT t.a FROM t JOIN hidden ON hidden.a = t.a", "hidden"),
    ] {
        let err = streamed_text(&mut e, sql).expect_err(sql);
        assert!(
            err.contains(&format!("permission denied for table {table}")),
            "{sql}: {err}"
        );
    }
    assert_eq!(streamed_text(&mut e, "SELECT a FROM t").unwrap(), 2);
    assert_eq!(streamed_text(&mut e, "SELECT a FROM c").unwrap(), 1);
    assert_eq!(
        streamed_text(&mut e, "SELECT t.a, c.a FROM t JOIN c ON c.a = t.a").unwrap(),
        1
    );
    // the probe can fail: ORDER BY materialises by construction
    assert!(streamed_text(&mut e, "SELECT a FROM t ORDER BY a").is_err());
}
