//! 9.2.0 — a collation `CREATE COLLATION` made is known on the read path,
//! on a thread that has run nothing else.

use spg_engine::{Engine, QueryResult};

#[test]
fn a_read_on_a_fresh_thread_knows_the_collation() {
    let mut e = Engine::new();
    e.execute("CREATE COLLATION c1 (provider = libc, locale = 'C')")
        .unwrap();
    let e = &e;
    let answer = std::thread::scope(|s| {
        s.spawn(|| e.execute_readonly("SELECT 'B' < 'a' COLLATE c1"))
            .join()
            .unwrap()
    });
    let QueryResult::Rows { rows, .. } = answer.expect("the collation is known") else {
        panic!("rows");
    };
    assert_eq!(rows[0].values[0], spg_storage::Value::Bool(true));
}
