use alloc::string::ToString;

use spg_storage::Value;

use crate::{CancelToken, Engine, QueryResult};

#[test]
fn preparing_and_binding_mysql_uses_the_private_transaction_catalog() {
    let mut engine = Engine::new();
    engine.set_mvcc_inplace(false);
    engine.execute("CREATE TABLE saved (i int)").unwrap();
    let tx = engine.alloc_tx_id();
    for sql in [
        "BEGIN",
        "CREATE TABLE local_t (i int)",
        "INSERT INTO local_t VALUES (1)",
    ] {
        engine.execute_in(sql, tx).unwrap();
    }
    engine.set_mysql_wire_session();
    assert!(engine.is_tx_open(tx));
    assert!(engine.seeing_tx(tx, |e| e.active_catalog().get("local_t").is_some()));
    assert!(engine.active_catalog().get("local_t").is_none());
    assert!(engine.active_catalog().get("saved").is_some());
    let original = engine.current_tx;
    let sql = "SELECT i FROM local_t WHERE i > $1 AND NOT 0x010203040506070809";
    let (params, cols, warned) = engine.prepare_mysql_binary(sql, tx).unwrap().unwrap();
    assert_eq!((params.len(), cols.len(), warned), (1, 1, 1));
    assert_eq!(cols[0].ty, spg_storage::DataType::Int);
    assert_eq!(engine.current_tx, original);
    assert_eq!(engine.mysql_warnings()[0].code, 1292);
    let bindings = [Value::BigInt(0)];
    let (stmt, render) = engine
        .prepare_mysql_binary_execute(tx, sql, &[], &bindings)
        .unwrap()
        .unwrap();
    assert!(render.is_none());
    assert!(!stmt.to_string().contains("hex:"));
    assert_eq!(engine.current_tx, original);
    let result = engine
        .execute_mysql_binary(stmt.clone(), &bindings, tx, sql, CancelToken::none())
        .unwrap();
    let QueryResult::Rows { rows, .. } = result else {
        panic!("{result:?}")
    };
    assert_eq!(rows[0].values, [Value::Int(1)]);
    assert_eq!(
        engine.mysql_warnings().len(),
        0,
        "{:?}",
        engine.mysql_warnings()
    );
    assert_eq!(engine.current_tx, original);
    assert!(
        engine
            .execute_mysql_binary(stmt, &[], tx, sql, CancelToken::none())
            .is_err()
    );
    assert_eq!(engine.current_tx, original);

    let refused = "SELECT i FROM local_t WHERE NOT 0x010203040506070809 AND gone > 1";
    assert!(engine.prepare_mysql_binary(refused, tx).unwrap().is_err());
    assert_eq!(
        engine
            .mysql_warnings()
            .iter()
            .map(|w| w.code)
            .collect::<alloc::vec::Vec<_>>(),
        [1292, 1054]
    );
    assert_eq!(engine.current_tx, original);
    engine.execute_in("ROLLBACK", tx).unwrap();
    assert!(engine.prepare_mysql_binary(sql, tx).unwrap().is_err());
    assert_eq!(
        engine
            .mysql_warnings()
            .iter()
            .map(|w| w.code)
            .collect::<alloc::vec::Vec<_>>(),
        [1146]
    );
    assert_eq!(engine.current_tx, original);
    assert!(engine.active_catalog().get("saved").is_some());
}

#[test]
fn binary_integer_condition_keeps_the_parameter_until_binding() {
    use spg_sql::ast::{CastTarget, Expr, Literal, Statement};

    let mut engine = Engine::new();
    engine.set_mysql_wire_session();
    engine.execute("CREATE TABLE e (i int)").unwrap();
    let tx = engine.alloc_tx_id();
    let sql = "SELECT i FROM e WHERE IF(0x010203040506070809, 1, $1) ORDER BY i";
    fn if_args(stmt: &Statement) -> &[Expr] {
        let Statement::Select(select) = stmt else {
            panic!("{stmt:?}")
        };
        let Some(Expr::FunctionCall { name, args, .. }) = &select.where_ else {
            panic!("{select:?}");
        };
        assert!(name.eq_ignore_ascii_case("if"));
        args
    }

    let parsed = engine.in_mysql_binary_tx(tx, |e| e.prepare(sql)).unwrap();
    assert!(matches!(if_args(&parsed)[2], Expr::Placeholder(1)));
    for (value, bigint) in [(Value::BigInt(1), true), (Value::Int(1), false)] {
        let params = [value];
        let (mut stmt, _) = engine
            .prepare_mysql_binary_execute(tx, sql, &[], &params)
            .unwrap()
            .unwrap();
        let before = if_args(&stmt);
        assert!(
            matches!(&before[0], Expr::Cast { target: CastTarget::Named(mark), .. } if mark.contains("hex:"))
        );
        assert!(
            matches!(&before[1], Expr::Cast { target: CastTarget::Text, expr } if matches!(&**expr, Expr::Literal(Literal::Integer(1))))
        );
        assert!(matches!(before[2], Expr::Placeholder(1)));
        engine.bind_parameters(&mut stmt, &params, &[]).unwrap();
        let expected = if_args(&stmt).to_vec();
        if bigint {
            assert!(
                matches!(&expected[2], Expr::Cast { target: CastTarget::BigInt, expr } if matches!(&**expr, Expr::Literal(Literal::Integer(1))))
            );
        } else {
            assert_eq!(expected[2], Expr::Literal(Literal::Integer(1)));
        }
        engine.fold_constants(&mut stmt);
        assert_eq!(if_args(&stmt), expected);
        let outcome = engine
            .execute_mysql_binary(stmt, &[], tx, sql, CancelToken::none())
            .unwrap();
        assert!(matches!(outcome, QueryResult::Rows { rows, .. } if rows.is_empty()));
        assert_eq!(
            engine
                .mysql_warnings()
                .iter()
                .map(|w| w.code)
                .collect::<alloc::vec::Vec<_>>(),
            [1292],
            "post-bind arguments: {expected:?}"
        );
    }
}

#[test]
fn a_logged_text_reads_back_in_a_mysql_session() {
    let text = "SELECT f('it''s \"q\" \\ `b`', '\\''') AS \"a \"\"b\"\" `c`\", \"d\" FROM t";
    assert_eq!(
        super::in_mysql_quotes(text),
        "SELECT f('it''s \"q\" \\\\ `b`', '\\\\''') AS `a \"b\" ``c```, `d` FROM t"
    );
}
