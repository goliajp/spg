use alloc::format;
use alloc::vec;
use alloc::vec::Vec;

use spg_sql::ast::{FromClause, Statement};
use spg_storage::Value;

use super::{derived_conditions, leading_join_conditions, local};
use crate::testkit::EnvConfig;
use crate::{Engine, QueryResult};

const POSITIVE_ON: &str = "SELECT t.i FROM t JOIN s ON t.i=s.i AND NOT 0x010203040506070809 JOIN u ON s.i=u.i ORDER BY t.i";
const NEGATIVE_ON: &str =
    "SELECT t.i FROM t JOIN s ON t.i=s.i AND 0x010203040506070809 JOIN u ON s.i=u.i ORDER BY t.i";
const NARROW_ON: &str =
    "SELECT t.i FROM t JOIN s ON t.i=s.i AND NOT 0x00 JOIN u ON s.i=u.i ORDER BY t.i";
const OUTER_WHERE: &str =
    "SELECT i FROM (SELECT i FROM t WHERE 1=0) d WHERE NOT 0x010203040506070809 ORDER BY i";
const INNER_WHERE: &str =
    "SELECT i FROM (SELECT i FROM t WHERE NOT 0x010203040506070809) d WHERE 1=0 ORDER BY i";
const NARROW_WHERE: &str = "SELECT i FROM (SELECT i FROM t WHERE 1=0) d WHERE NOT 0x00 ORDER BY i";

fn setup(deterministic: bool) -> Engine {
    let mut e = Engine::new().with_env_cfg(
        EnvConfig::builder()
            .plan_deterministic(deterministic)
            .build(),
    );
    e.set_mysql_wire_session();
    for name in ["t", "s", "u"] {
        e.execute(&format!("CREATE TABLE {name} (i INT)")).unwrap();
    }
    e.execute("INSERT INTO t VALUES (1),(2),(3),(4),(5),(6),(7),(8),(9),(10),(11),(12),(13),(14),(15),(16)")
        .unwrap();
    e.execute("INSERT INTO s VALUES (1),(2),(3),(4)").unwrap();
    e.execute("INSERT INTO u VALUES (2),(3)").unwrap();
    e.execute("ANALYZE TABLE t,s,u").unwrap();
    assert!(!e.seen_statistics().is_empty());
    e
}

fn select(stmt: &Statement) -> &spg_sql::ast::SelectStatement {
    match stmt {
        Statement::Explain(explain) => select(&explain.inner),
        Statement::Select(query) => query,
        _ => panic!("{stmt:?}"),
    }
}

fn source_order(from: &FromClause) -> Vec<&str> {
    core::iter::once(&from.primary)
        .chain(from.joins.iter().map(|join| &join.table))
        .map(|table| table.alias.as_deref().unwrap_or(&table.name))
        .collect()
}

fn rows_and_diagnostics(engine: &mut Engine, sql: &str) -> (Vec<Value<'static>>, Vec<u16>) {
    let QueryResult::Rows { rows: actual, .. } = engine.execute(sql).unwrap() else {
        panic!("{sql}");
    };
    (
        actual
            .into_iter()
            .map(|row| row.values[0].clone())
            .collect(),
        engine.mysql_warnings().iter().map(|w| w.code).collect(),
    )
}

#[test]
fn marked_on_is_preserved_when_a_join_would_reorder() {
    let mut e = setup(false);
    let mut deterministic = setup(true);
    let narrow = e.prepare(NARROW_ON).unwrap();
    let changed_order = source_order(select(&narrow).from.as_ref().unwrap());
    assert_ne!(changed_order, ["t", "s", "u"]);
    let ordinary = deterministic.prepare(NARROW_ON).unwrap();
    assert_eq!(
        source_order(select(&ordinary).from.as_ref().unwrap()),
        ["t", "s", "u"]
    );

    // A wide literal in a projection leaves the same JOIN eligible for reorder.
    let projection = e
        .prepare(&NARROW_ON.replacen("t.i FROM", "t.i, NOT 0x010203040506070809 FROM", 1))
        .unwrap();
    assert!(
        matches!(&select(&projection).items[1], spg_sql::ast::SelectItem::Expr { expr, .. } if local(expr))
    );
    assert_eq!(
        source_order(select(&projection).from.as_ref().unwrap()),
        changed_order
    );
    let actual = [POSITIVE_ON, NEGATIVE_ON, NARROW_ON].map(|sql| {
        let outcome = rows_and_diagnostics(&mut e, sql);
        let marked = e.prepare(sql).unwrap();
        let query = select(&marked);
        (
            outcome,
            leading_join_conditions(query),
            source_order(query.from.as_ref().unwrap())
                .into_iter()
                .map(alloc::string::String::from)
                .collect::<Vec<_>>(),
        )
    });
    let written = ["t", "s", "u"].map(alloc::string::String::from).to_vec();
    assert_eq!(
        actual,
        [
            (
                (vec![Value::Int(2), Value::Int(3)], vec![1292]),
                true,
                written.clone()
            ),
            ((vec![], vec![1292]), true, written),
            (
                (vec![Value::Int(2), Value::Int(3)], vec![]),
                false,
                changed_order
                    .into_iter()
                    .map(alloc::string::String::from)
                    .collect(),
            ),
        ]
    );

    for sql in [POSITIVE_ON, NEGATIVE_ON] {
        // The generic reorder permutes this very AST and loses the constant edge.
        let mut permuted = select(&deterministic.prepare(sql).unwrap()).clone();
        crate::reorder::reorder_joins_with(
            &mut permuted,
            &e.world.catalog,
            &e.seen_statistics(),
            false,
        );
        assert_ne!(
            source_order(permuted.from.as_ref().unwrap()),
            ["t", "s", "u"]
        );
        assert!(!leading_join_conditions(&permuted));
    }
    let nested = "SELECT s.i FROM t LEFT JOIN (s JOIN u ON s.i=u.i AND NOT 0x010203040506070809) ON t.i=s.i WHERE t.i IN (2, 3) ORDER BY s.i";
    assert_eq!(
        rows_and_diagnostics(&mut deterministic, nested),
        (vec![Value::Int(2), Value::Int(3)], vec![1292]),
    );
}

#[test]
fn marked_derived_filters_keep_their_blocks_through_preprocessing() {
    let mut e = setup(false);
    let mut diagnostics = Vec::new();
    let mut shapes = Vec::new();
    for sql in [OUTER_WHERE, INNER_WHERE, NARROW_WHERE] {
        let result = e.execute(sql).unwrap();
        assert!(
            matches!(result, QueryResult::Rows { rows, .. } if rows.is_empty()),
            "{sql}"
        );
        diagnostics.push(
            e.mysql_warnings()
                .iter()
                .map(|w| w.code)
                .collect::<Vec<_>>(),
        );
        for text in [sql.into(), format!("EXPLAIN {sql}")] {
            let stmt = e.prepare(&text).unwrap();
            let query = select(&stmt);
            let primary = &query.from.as_ref().unwrap().primary;
            shapes.push((
                primary.lateral_subquery.is_some(),
                derived_conditions(query, primary),
            ));
        }
    }
    assert_eq!(
        (diagnostics, shapes),
        (
            vec![vec![1292], vec![1292], vec![]],
            vec![
                (true, true),
                (true, true),
                (true, true),
                (true, true),
                (false, false),
                (false, false)
            ],
        ),
    );
}

#[test]
fn cached_marked_plans_keep_source_order_when_reprocessed() {
    let mut e = setup(false);
    let with_clock = POSITIVE_ON.replacen("t.i FROM", "t.i, NOW() FROM", 1);
    for (sql, needs_preprocess) in [(POSITIVE_ON, false), (with_clock.as_str(), true)] {
        assert!(e.plan_cache().get_snapshot(sql).is_none());
        for _ in 0..2 {
            let stmt = e.prepare_cached(sql).unwrap();
            let query = select(&stmt);
            assert_eq!(source_order(query.from.as_ref().unwrap()), ["t", "s", "u"]);
            assert!(leading_join_conditions(query));
            let plan = e.plan_cache().get_snapshot(sql).unwrap();
            assert_eq!(plan.needs_preprocess, needs_preprocess);
        }
    }
    let previous_stats = e.seen_statistics().version();
    e.execute("ANALYZE TABLE t").unwrap();
    let new_stats = e.seen_statistics().version();
    assert_ne!(new_stats, previous_stats);
    let stmt = e.prepare_cached(POSITIVE_ON).unwrap();
    assert!(leading_join_conditions(select(&stmt)));
    assert_eq!(
        e.plan_cache()
            .get_snapshot(POSITIVE_ON)
            .unwrap()
            .statistics_version,
        new_stats
    );
}
