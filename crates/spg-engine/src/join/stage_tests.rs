extern crate std;

use alloc::vec::Vec;
use core::cell::RefCell;

use spg_storage::Value;

use crate::{Engine, QueryResult};

std::thread_local! {
    static STAGE_ROWS: RefCell<Option<Vec<usize>>> = const { RefCell::new(None) };
}

pub(super) fn record_stage_rows(rows: usize) {
    STAGE_ROWS.with_borrow_mut(|stages| {
        if let Some(stages) = stages {
            stages.push(rows);
        }
    });
}

fn assert_join(sql: &str, expected_stage_rows: &[usize]) {
    let mut engine = Engine::new();
    for setup in [
        "CREATE TABLE ka (id int PRIMARY KEY)",
        "CREATE TABLE kb (id int PRIMARY KEY, a int, tag int)",
        "CREATE TABLE kc (id int PRIMARY KEY, b int)",
        "INSERT INTO ka VALUES (1), (2), (3)",
        "INSERT INTO kb VALUES (10, 2, 1), (11, 2, 3), (12, 1, 1)",
        "INSERT INTO kc VALUES (20, 10), (21, 10)",
    ] {
        engine.execute(setup).unwrap();
    }

    STAGE_ROWS.replace(Some(Vec::new()));
    let result = engine.execute(sql);
    let stage_rows = STAGE_ROWS.take().unwrap();
    let QueryResult::Rows { rows, .. } = result.unwrap() else {
        panic!("expected join rows");
    };
    let values: Vec<_> = rows.iter().map(|row| row.values.as_slice()).collect();
    let expected: [&[Value<'_>]; 3] = [
        &[Value::Int(1), Value::Int(10), Value::Int(20)],
        &[Value::Int(1), Value::Int(10), Value::Int(21)],
        &[Value::Int(3), Value::Int(11), Value::Null],
    ];
    assert_eq!(values, expected);
    assert_eq!(stage_rows, expected_stage_rows);
}

#[test]
fn explicit_join_keys_beside_a_left_join() {
    assert_join(
        "SELECT c2.id, i.id, con.id FROM ka c CROSS JOIN ka c2
         JOIN kb i ON c.id = i.a AND c2.id = i.tag
         LEFT JOIN kc con ON con.b = i.id WHERE c.id = 2 ORDER BY 1, 2, 3",
        &[3, 2, 3],
    );
}

#[test]
fn where_join_keys_beside_a_left_join() {
    assert_join(
        "SELECT c2.id, i.id, con.id FROM ka c, ka c2, kb i
         LEFT JOIN kc con ON con.b = i.id
         WHERE c.id = 2 AND c.id = i.a AND c2.id = i.tag ORDER BY 1, 2, 3",
        &[3, 2, 3],
    );
}

#[test]
fn where_expression_stays_after_the_join() {
    assert_join(
        "SELECT c2.id, i.id, con.id FROM ka c, ka c2, kb i
         LEFT JOIN kc con ON con.b = i.id
         WHERE c.id = 2 AND c.id = i.a + 0 AND c2.id = i.tag + 0 ORDER BY 1, 2, 3",
        &[3, 9, 12],
    );
}
