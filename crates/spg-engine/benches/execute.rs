// Bench code allow-list — see crates/spg-crypto/benches/hash.rs for rationale.
#![allow(
    clippy::cast_lossless,
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss,
    clippy::doc_markdown,
    clippy::useless_conversion,
    clippy::similar_names
)]

//! Stone-level criterion bench for `spg-engine`. End-to-end execute
//! cost from raw SQL bytes to QueryResult, over a pre-populated
//! catalog. Covers:
//!   * tiny constant SELECT  (parser-only-ish)
//!   * SELECT with WHERE     (full filter path)
//!   * SELECT with aggregate (group_by + count)
//!   * INSERT one row        (catalog mutate hot path)

use criterion::{Criterion, criterion_group, criterion_main};
use spg_engine::{Engine, mysql_logged_text};
use spg_sql::ast::Statement;
use std::hint::black_box;

fn fresh_engine() -> Engine {
    let mut eng = Engine::new();
    eng.execute("CREATE TABLE users (id INT NOT NULL, name TEXT NOT NULL, score FLOAT)")
        .unwrap();
    // Populate with 100 rows so the hot path actually walks data.
    for i in 0..100 {
        let sql = format!(
            "INSERT INTO users VALUES ({i}, 'user-{i}', {})",
            i as f64 * 0.1
        );
        eng.execute(&sql).unwrap();
    }
    eng
}

fn bench_select_one(c: &mut Criterion) {
    let mut eng = Engine::new();
    c.bench_function("execute_select_const", |b| {
        b.iter(|| {
            let r = eng.execute(black_box("SELECT 1")).expect("ok");
            black_box(r);
        });
    });
}

fn bench_select_where(c: &mut Criterion) {
    let mut eng = fresh_engine();
    c.bench_function("execute_select_where_n100", |b| {
        b.iter(|| {
            let r = eng
                .execute(black_box("SELECT id, name FROM users WHERE id = 42"))
                .expect("ok");
            black_box(r);
        });
    });
    // Same query, this time with an explicit BTree index on `id`. The
    // engine planner picks it up via `try_index_seek`, so the scan
    // collapses to a single B-tree lookup.
    let mut eng_idx = fresh_engine();
    eng_idx
        .execute("CREATE INDEX users_id_idx ON users (id)")
        .unwrap();
    c.bench_function("execute_select_where_n100_indexed", |b| {
        b.iter(|| {
            let r = eng_idx
                .execute(black_box("SELECT id, name FROM users WHERE id = 42"))
                .expect("ok");
            black_box(r);
        });
    });
}

fn bench_select_aggregate(c: &mut Criterion) {
    let mut eng = fresh_engine();
    c.bench_function("execute_select_count_group_n100", |b| {
        b.iter(|| {
            let r = eng
                .execute(black_box("SELECT COUNT(*) FROM users WHERE id < 50"))
                .expect("ok");
            black_box(r);
        });
    });
}

fn bench_order_limit(c: &mut Criterion) {
    // Larger table so the difference between full sort O(n log n) and
    // partial sort O(n) is measurable.
    let mut eng = Engine::new();
    eng.execute("CREATE TABLE items (id INT NOT NULL, weight FLOAT)")
        .unwrap();
    for i in 0..1000 {
        let sql = format!(
            "INSERT INTO items VALUES ({i}, {})",
            (1000 - i) as f64 * 0.001
        );
        eng.execute(&sql).unwrap();
    }
    c.bench_function("execute_select_order_limit_k_n1000", |b| {
        b.iter(|| {
            let r = eng
                .execute(black_box(
                    "SELECT id, weight FROM items ORDER BY weight DESC LIMIT 10",
                ))
                .expect("ok");
            black_box(r);
        });
    });
}

fn bench_insert_one(c: &mut Criterion) {
    c.bench_function("execute_insert_one", |b| {
        b.iter_batched(
            fresh_engine,
            |mut eng| {
                let r = eng
                    .execute(black_box("INSERT INTO users VALUES (999, 'nine', 9.9)"))
                    .expect("ok");
                black_box(r);
            },
            criterion::BatchSize::SmallInput,
        );
    });
}

/// What logging a prepared write with its parameters bound costs.
fn bench_bind_final_render(c: &mut Criterion) {
    let values: Vec<String> = (0..1000).map(|i| format!("({i}, 'user-{i}')")).collect();
    let sql = format!("INSERT INTO users (id, name) VALUES {}", values.join(", "));
    let stmt = spg_sql::parser::parse_statement(&sql).expect("parses");
    let renders: [(&str, fn(&Statement) -> String); 2] = [
        ("bind_final_render_1000_rows", Statement::to_string),
        ("bind_final_render_1000_rows_logged", mysql_logged_text),
    ];
    for (id, render) in renders {
        c.bench_function(id, |b| {
            b.iter_batched(
                || stmt.clone(),
                |stmt| black_box(render(&stmt)),
                criterion::BatchSize::SmallInput,
            );
        });
    }
}

criterion_group!(
    benches,
    bench_select_one,
    bench_select_where,
    bench_select_aggregate,
    bench_order_limit,
    bench_insert_one,
    bench_bind_final_render
);
criterion_main!(benches);
