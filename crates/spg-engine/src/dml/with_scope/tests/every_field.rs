//! One statement for every field of the tree that can hold a reference to a
//! relation. In each, the outer WITH query `b` is read at that field alone:
//! the walk must report it free there and rename it there.

use spg_sql::ast::JsonTableOnBehavior;

use super::*;

/// The field's number, the statement (`$P` the outer list, `$S` a sub-select
/// that reads it), and the field as the parser filled it.
type Row = (usize, &'static str, fn(&CteBody) -> String);

fn insert(b: &CteBody) -> &InsertStatement {
    let CteBody::Insert(s) = b else {
        panic!("{b:?}");
    };
    s
}

fn update(b: &CteBody) -> &UpdateStatement {
    let CteBody::Update(s) = b else {
        panic!("{b:?}");
    };
    s
}

fn delete(b: &CteBody) -> &DeleteStatement {
    let CteBody::Delete(s) = b else {
        panic!("{b:?}");
    };
    s
}

fn merge(b: &CteBody) -> &MergeStatement {
    let CteBody::Merge(s) = b else {
        panic!("{b:?}");
    };
    s
}

/// The query of `INSERT INTO t SELECT …`.
fn query(b: &CteBody) -> &SelectStatement {
    insert(b).select_source.as_ref().expect("a query")
}

fn from(b: &CteBody) -> &FromClause {
    query(b).from.as_ref().expect("a FROM")
}

fn item(b: &CteBody) -> &TableRef {
    &from(b).primary
}

/// The item in the subquery the parser puts a JSON_TABLE or XMLTABLE in.
fn wrapped(b: &CteBody) -> &TableRef {
    let query = item(b).lateral_subquery.as_ref().unwrap();
    &query.from.as_ref().unwrap().primary
}

fn json(b: &CteBody) -> &spg_sql::ast::JsonTable {
    wrapped(b).json_table.as_ref().expect("a JSON_TABLE")
}

/// The behaviors ON EMPTY and ON ERROR of the item's only column.
fn behaviors(b: &CteBody) -> (&JsonTableOnBehavior, &JsonTableOnBehavior) {
    let [
        spg_sql::ast::JsonTableColumn::Regular {
            on_empty, on_error, ..
        },
    ] = json(b).columns.as_slice()
    else {
        panic!("{b:?}");
    };
    (on_empty, on_error)
}

fn conflict(b: &CteBody) -> &OnConflictClause {
    insert(b).on_conflict.as_ref().expect("an ON CONFLICT")
}

/// SET and WHERE of the DO UPDATE.
fn do_update(b: &CteBody) -> (&Vec<(String, Expr)>, &Option<Expr>) {
    let OnConflictAction::Update {
        assignments,
        where_,
    } = &conflict(b).action
    else {
        panic!("{b:?}");
    };
    (assignments, where_)
}

fn sources(b: &CteBody) -> &UpdateFromSources {
    let sources = match b {
        CteBody::Update(s) => &s.from_sources,
        CteBody::Delete(s) => &s.using,
        _ => panic!("{b:?}"),
    };
    sources.as_ref().expect("a source list")
}

fn written(b: &CteBody) -> &WrittenDml {
    sources(b).written.as_ref().expect("the clauses as written")
}

fn when(b: &CteBody) -> &MergeWhenClause {
    let [clause] = merge(b).clauses.as_slice() else {
        panic!("{b:?}");
    };
    clause
}

/// The expression of the query's first item, and its only condition.
fn first(b: &CteBody) -> &Expr {
    let SelectItem::Expr { expr, .. } = &query(b).items[0] else {
        panic!("{b:?}");
    };
    expr
}

/// ORDER BY and FILTER of an aggregate.
fn aggregate(b: &CteBody) -> (String, String) {
    let Expr::AggregateOrdered {
        order_by, filter, ..
    } = first(b)
    else {
        panic!("{b:?}");
    };
    (text(order_by), text(filter))
}

/// PARTITION BY and FILTER of a window call.
fn window(b: &CteBody) -> (String, String) {
    let Expr::WindowFunction {
        partition_by,
        filter,
        ..
    } = first(b)
    else {
        panic!("{b:?}");
    };
    (text(partition_by), text(filter))
}

const EVERY: &[Row] = &[
    (
        1,
        "$P INSERT INTO t WITH a AS (SELECT i FROM b) SELECT i FROM a",
        |b| text(&query(b).ctes),
    ),
    (
        2,
        "$P INSERT INTO t SELECT DISTINCT ON ($S) i FROM u ORDER BY $S, i",
        |b| text(&query(b).distinct_on),
    ),
    (3, "$P INSERT INTO t SELECT $S", |b| text(&query(b).items)),
    (4, "$P INSERT INTO t SELECT i FROM b", |b| text(item(b))),
    (
        5,
        "$P INSERT INTO t SELECT u.i FROM u JOIN b ON b.i = u.i",
        |b| text(&from(b).joins[0].table),
    ),
    (
        6,
        "$P INSERT INTO t SELECT u.i FROM u JOIN m ON m.i > $S",
        |b| text(&from(b).joins[0].on),
    ),
    (7, "$P INSERT INTO t SELECT i FROM u WHERE i IN $S", |b| {
        text(&query(b).where_)
    }),
    (
        8,
        "$P INSERT INTO t SELECT max(i) FROM u GROUP BY $S",
        |b| text(&query(b).group_by),
    ),
    (
        9,
        "$P INSERT INTO t SELECT max(i) FROM u HAVING max(i) > $S",
        |b| text(&query(b).having),
    ),
    (
        10,
        "$P INSERT INTO t SELECT 1 UNION ALL SELECT i FROM b",
        |b| text(&query(b).unions),
    ),
    (11, "$P INSERT INTO t SELECT i FROM u ORDER BY $S", |b| {
        text(&query(b).order_by)
    }),
    (12, "$P INSERT INTO t SELECT i FROM u LIMIT $S", |b| {
        text(&query(b).limit)
    }),
    (13, "$P INSERT INTO t SELECT i FROM u OFFSET $S", |b| {
        text(&query(b).offset)
    }),
    (
        14,
        "$P INSERT INTO t SELECT i FROM u WINDOW w AS (ORDER BY $S)",
        |b| text(&query(b).window_check_exprs),
    ),
    (
        15,
        "$P INSERT INTO t SELECT i FROM (SELECT i FROM b) s",
        |b| text(&item(b).lateral_subquery),
    ),
    (
        16,
        "$P INSERT INTO t SELECT u.i FROM u LEFT JOIN (m JOIN b ON true) ON true",
        |b| {
            let joined = &from(b).joins[0].table;
            assert!(joined.nested_join);
            text(&joined.lateral_subquery)
        },
    ),
    (17, "$P INSERT INTO t SELECT x.i FROM b AS x(i)", |b| {
        assert!(item(b).renamed_relation);
        text(&item(b).lateral_subquery)
    }),
    (
        18,
        "$P INSERT INTO t SELECT x FROM unnest(ARRAY(SELECT i FROM b)) AS x",
        |b| text(&item(b).unnest_expr),
    ),
    (
        19,
        "$P INSERT INTO t SELECT x FROM generate_series(1, $S) AS x",
        |b| text(&item(b).generate_series_args),
    ),
    (
        20,
        "$P INSERT INTO t SELECT 1 FROM jsonb_each_text((SELECT jsonb_build_object('k', i) FROM b))",
        |b| text(&item(b).jsonb_each_text_arg),
    ),
    (
        21,
        "$P INSERT INTO t SELECT i FROM jsonb_populate_record(NULL::t, (SELECT jsonb_build_object('i', i) FROM b))",
        |b| text(&item(b).table_fn_call),
    ),
    (
        22,
        "$P INSERT INTO t SELECT 1 FROM ROWS FROM (generate_series(1, $S))",
        |b| text(&item(b).rows_from),
    ),
    (
        23,
        "$P INSERT INTO t SELECT x FROM JSON_TABLE((SELECT to_jsonb(i) FROM b), '$' COLUMNS (x int PATH '$'))",
        |b| text(&json(b).doc),
    ),
    (
        24,
        "$P INSERT INTO t SELECT x FROM JSON_TABLE('1'::jsonb, '$' PASSING $S AS v COLUMNS (x int PATH '$v'))",
        |b| text(&json(b).passing),
    ),
    (
        25,
        "$P INSERT INTO t SELECT x FROM XMLTABLE('/r' PASSING (SELECT xmlelement(name r, i) FROM b) COLUMNS x int PATH '.')",
        |b| text(&wrapped(b).xml_table),
    ),
    (
        26,
        "$P, c AS (WITH a AS (SELECT i FROM b) INSERT INTO t SELECT i FROM a RETURNING i) SELECT * FROM c",
        |b| text(&insert(b).ctes),
    ),
    (27, "$P INSERT INTO t VALUES ($S)", |b| {
        text(&insert(b).rows)
    }),
    (
        28,
        "$P INSERT INTO t VALUES (1) ON CONFLICT ((i + $S)) DO NOTHING",
        |b| text(&conflict(b).target),
    ),
    (
        29,
        "$P INSERT INTO t VALUES (1) ON CONFLICT (i) WHERE i > $S DO NOTHING",
        |b| text(&conflict(b).index_where),
    ),
    (
        30,
        "$P INSERT INTO k VALUES (1) ON CONFLICT (i) DO UPDATE SET i = $S",
        |b| text(do_update(b).0),
    ),
    (
        31,
        "$P INSERT INTO k VALUES (1) ON CONFLICT (i) DO UPDATE SET i = 2 WHERE k.i < $S",
        |b| text(do_update(b).1),
    ),
    (32, "$P INSERT INTO t VALUES (1) RETURNING $S", |b| {
        text(&insert(b).returning)
    }),
    (
        33,
        "$P, c AS (WITH a AS (SELECT i FROM b) UPDATE m SET i = m.i + 100 FROM a WHERE m.i = a.i RETURNING m.i) SELECT * FROM c",
        |b| text(&update(b).ctes),
    ),
    (34, "$P UPDATE m SET i = $S", |b| {
        text(&update(b).assignments)
    }),
    (
        35,
        "$P UPDATE m SET i = b.i FROM b WHERE m.i = b.i + 25 RETURNING b.i",
        |b| text(&sources(b).from),
    ),
    (
        36,
        "$P UPDATE m SET i = 1 FROM u WHERE m.i = u.i AND u.i IN $S",
        |b| text(&sources(b).sub_where),
    ),
    (
        37,
        "$P UPDATE m SET i = $S FROM u WHERE m.i = u.i + 25",
        |b| text(&written(b).assignments),
    ),
    (
        38,
        "$P UPDATE m SET i = 1 FROM u WHERE m.i = u.i RETURNING $S",
        |b| text(&written(b).returning),
    ),
    (39, "$P UPDATE m SET i = 1 WHERE i IN $S", |b| {
        text(&update(b).where_)
    }),
    (40, "$P UPDATE m SET i = 1 ORDER BY $S LIMIT 1", |b| {
        text(&update(b).order_limit)
    }),
    (41, "$P UPDATE m SET i = 1 RETURNING $S", |b| {
        text(&update(b).returning)
    }),
    (
        42,
        "$P, c AS (WITH a AS (SELECT i FROM b) DELETE FROM m USING a WHERE m.i = a.i RETURNING m.i) SELECT * FROM c",
        |b| text(&delete(b).ctes),
    ),
    (43, "$P DELETE FROM m WHERE i IN $S", |b| {
        text(&delete(b).where_)
    }),
    (44, "$P DELETE FROM m ORDER BY $S LIMIT 1", |b| {
        text(&delete(b).order_limit)
    }),
    (45, "$P DELETE FROM m RETURNING $S", |b| {
        text(&delete(b).returning)
    }),
    (
        46,
        "$P DELETE FROM m USING b WHERE m.i = b.i + 25 RETURNING b.i",
        |b| text(&sources(b).from),
    ),
    (
        47,
        "$P DELETE FROM m USING u WHERE m.i = u.i AND u.i IN $S",
        |b| text(&sources(b).sub_where),
    ),
    (
        48,
        "$P DELETE FROM m USING u WHERE m.i = u.i RETURNING $S",
        |b| text(&written(b).returning),
    ),
    (
        49,
        "$P, c AS (WITH a AS (SELECT i FROM b) MERGE INTO m USING a ON m.i = a.i WHEN NOT MATCHED THEN INSERT VALUES (a.i) RETURNING m.i) SELECT * FROM c",
        |b| text(&merge(b).ctes),
    ),
    (
        50,
        "$P MERGE INTO m USING b ON m.i = b.i WHEN NOT MATCHED THEN INSERT VALUES (b.i)",
        |b| alloc::format!("name: {:?}", merge(b).source),
    ),
    (
        51,
        "$P MERGE INTO m USING (SELECT i FROM b) s ON m.i = s.i WHEN NOT MATCHED THEN INSERT VALUES (s.i)",
        |b| text(&merge(b).source_select),
    ),
    (
        52,
        "$P MERGE INTO m USING u ON m.i = u.i + $S WHEN MATCHED THEN DELETE",
        |b| text(&merge(b).on),
    ),
    (
        53,
        "$P MERGE INTO m USING u ON m.i = u.i WHEN MATCHED AND m.i > $S THEN DELETE",
        |b| text(&when(b).condition),
    ),
    (
        54,
        "$P MERGE INTO m USING u ON m.i = u.i WHEN NOT MATCHED THEN INSERT VALUES ($S)",
        |b| text(&when(b).action),
    ),
    (
        55,
        "$P MERGE INTO m USING u ON m.i = u.i + 25 WHEN MATCHED THEN UPDATE SET i = $S",
        |b| text(&when(b).action),
    ),
    (
        56,
        "$P MERGE INTO m USING u ON m.i = u.i WHEN NOT MATCHED THEN INSERT VALUES (u.i) RETURNING $S",
        |b| text(&merge(b).returning),
    ),
    (
        57,
        "$P, c AS (SELECT i FROM b) INSERT INTO t SELECT i FROM c",
        |b| text(b),
    ),
    (
        58,
        "$P INSERT INTO t SELECT count(*) FILTER (WHERE EXISTS (SELECT 1 FROM b WHERE b.i = u.i)) FROM u",
        |b| aggregate(b).1,
    ),
    (
        59,
        "$P INSERT INTO t SELECT sum(u.i) FILTER (WHERE EXISTS (SELECT 1 FROM b WHERE b.i = u.i)) OVER () FROM u",
        |b| window(b).1,
    ),
    (
        60,
        "$P INSERT INTO t SELECT i FROM u WHERE EXISTS (SELECT 1 FROM b WHERE b.i = u.i)",
        |b| {
            let Some(Expr::Exists { subquery, .. }) = &query(b).where_ else {
                panic!("{b:?}");
            };
            text(subquery)
        },
    ),
    (
        61,
        "$P INSERT INTO t SELECT max(i ORDER BY $S) FROM u",
        |b| aggregate(b).0,
    ),
    (
        62,
        "$P INSERT INTO t SELECT sum(i) OVER (PARTITION BY $S) FROM u",
        |b| window(b).0,
    ),
    (63, "$P INSERT INTO t SELECT i FROM b", |b| {
        text(&insert(b).select_source)
    }),
    // a bare sub-select is no DEFAULT, one inside an operator is
    (
        64,
        "$P INSERT INTO t SELECT x FROM JSON_TABLE('{}'::jsonb, '$' COLUMNS (x int PATH '$.a' DEFAULT 0 + $S ON EMPTY))",
        |b| text(behaviors(b).0),
    ),
    (
        65,
        r#"$P INSERT INTO t SELECT x FROM JSON_TABLE('"z"'::jsonb, '$' COLUMNS (x int PATH '$' DEFAULT 0 + $S ON ERROR))"#,
        |b| text(behaviors(b).1),
    ),
    // no statement has a DEFAULT here: the test fills it by hand
    (
        66,
        r#"$P INSERT INTO t SELECT x FROM JSON_TABLE('"z"'::jsonb, '$' COLUMNS (x int PATH '$') ERROR ON ERROR)"#,
        |b| text(&json(b).on_error),
    ),
];

/// What a row's walk is run on: the body of its query `c`, else the statement.
fn walked(number: usize, sql: &str) -> CteBody {
    let sql = (sql.replace("$P", "WITH b AS (SELECT 5 AS i)")).replace("$S", "(SELECT i FROM b)");
    let dialect = match number {
        40 | 44 => MYSQL,
        _ => Dialect::PG,
    };
    let (mut walked, ctes) = body(&sql, dialect);
    if let Some(c) = ctes.into_iter().find(|c| c.name == "c") {
        walked = c.body;
    }
    if number == 66 {
        let CteBody::Insert(s) = &mut walked else {
            panic!("{sql}");
        };
        let from = s.select_source.as_mut().and_then(|q| q.from.as_mut());
        let query = from.and_then(|f| f.primary.lateral_subquery.as_mut());
        let item = &mut query.unwrap().from.as_mut().unwrap().primary;
        let read = spg_sql::parser::parse_expression("(SELECT i FROM b)").unwrap();
        item.json_table.as_mut().unwrap().on_error = JsonTableOnBehavior::Default(read.into());
    }
    walked
}

#[test]
fn the_walk_reaches_every_field_that_can_name_a_relation() {
    assert_eq!(EVERY.len(), 66);
    let named = |text: &str, name: &str| text.matches(&alloc::format!("name: {name:?}")).count();
    let mut wrong = Vec::new();
    for (at, &(number, sql, field)) in EVERY.iter().enumerate() {
        assert_eq!(number, at + 1);
        let mut statement = walked(number, sql);
        let before = named(&field(&statement), "b");
        assert!(before > 0, "{number} is not filled: {statement:?}");
        let read = free(&mut statement, false);
        rename(&mut statement, "b", "moved");
        let after = named(&field(&statement), "moved");
        let left = named(&text(&statement), "b");
        let now = free(&mut statement, false);
        let has = |names: &[String], name: &str| names.iter().any(|n| n == name);
        if after != before || left > 0 || !has(&read, "b") || has(&now, "b") || !has(&now, "moved")
        {
            wrong.push(alloc::format!(
                "{number} {sql}: {before} reads, {after} moved, {left} left, free {read:?} then {now:?}"
            ));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
