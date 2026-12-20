//! 9.2.0 — the rows a freeze moved to a cold segment are read and written
//! whichever database, schema or temporary table stands in front of their
//! table's name. A read of `spg.t` from another MySQL database, or of
//! `public.t` behind a table `t` earlier on the search path, left the
//! frozen rows out, and an UPDATE or DELETE by key changed none of them.
//! The table in front has its columns in another order: a segment is found
//! by its number, and only read by the wrong table's layout.

use spg_engine::{Engine, QueryResult};

fn rows(e: &mut Engine, sql: &str) -> String {
    match e.execute(sql).unwrap_or_else(|err| panic!("{sql}: {err}")) {
        QueryResult::Rows { rows, .. } => (rows.iter())
            .map(|r| {
                (r.values.iter())
                    .map(spg_engine::eval::value_to_text)
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .collect::<Vec<_>>()
            .join(", "),
        other => panic!("{sql}: {other:?}"),
    }
}

fn run(e: &mut Engine, all: &[&str]) {
    for sql in all {
        e.execute(sql).unwrap_or_else(|err| panic!("{sql}: {err}"));
    }
}

/// Freeze the first two rows of the table stored under `key`.
fn freeze(e: &mut Engine, key: &str) {
    let table = e.catalog().get_by_key(key).unwrap();
    let index = table.indices()[0].name.clone();
    let frozen = e.freeze_oldest_to_cold(key, &index, 2).unwrap().frozen_rows;
    assert_eq!(frozen, 2, "{key}");
}

/// Every read of `t`, whose four rows hold `{own}1` to `{own}4`.
fn reads_all(e: &mut Engine, t: &str, own: &str) {
    let all = |ids: &[u32]| {
        let row = |n: &u32| format!("{n} {own}{n}");
        ids.iter().map(row).collect::<Vec<_>>().join(", ")
    };
    for (sql, ids) in [
        (
            format!("SELECT id, v FROM {t} ORDER BY id"),
            &[1, 2, 3, 4][..],
        ),
        (format!("SELECT id, v FROM {t} WHERE id = 1"), &[1]),
        (
            format!("SELECT id, v FROM {t} WHERE id IN (2, 4) ORDER BY id"),
            &[2, 4],
        ),
        (
            format!("SELECT id, v FROM {t} WHERE v < '{own}3' ORDER BY id DESC LIMIT 2"),
            &[2, 1],
        ),
        (
            format!("SELECT a.id, b.v FROM {t} a JOIN {t} b ON a.id = b.id ORDER BY a.id"),
            &[1, 2, 3, 4],
        ),
    ] {
        assert_eq!(rows(e, &sql), all(ids), "{sql}");
    }
    let sql = format!("SELECT count(*), min(v), max(v) FROM {t}");
    assert_eq!(rows(e, &sql), format!("4 {own}1 {own}4"), "{sql}");
}

#[test]
fn a_mysql_session_reads_and_writes_frozen_rows_of_another_database() {
    let mut e = Engine::new();
    e.set_mysql_wire_session();
    assert!(e.name_home_database("spg"));
    run(
        &mut e,
        &[
            "CREATE TABLE t (id INT PRIMARY KEY, v VARCHAR(9))",
            "INSERT INTO t VALUES (1,'s1'),(2,'s2'),(3,'s3'),(4,'s4')",
        ],
    );
    freeze(&mut e, "t");
    run(&mut e, &["CREATE DATABASE ld", "USE ld"]);
    reads_all(&mut e, "spg.t", "s");
    // a table of the same name here
    run(
        &mut e,
        &[
            "CREATE TABLE t (id INT PRIMARY KEY, v VARCHAR(9))",
            "INSERT INTO t VALUES (1,'l1'),(2,'l2'),(3,'l3'),(4,'l4')",
        ],
    );
    reads_all(&mut e, "spg.t", "s");
    run(
        &mut e,
        &[
            "UPDATE spg.t SET v = 'new' WHERE id = 1",
            "DELETE FROM spg.t WHERE v = 's2'",
        ],
    );
    let all = "SELECT id, v FROM spg.t ORDER BY id";
    assert_eq!(rows(&mut e, all), "1 new, 3 s3, 4 s4");
    reads_all(&mut e, "t", "l");
}

#[test]
fn a_postgresql_session_reaches_frozen_rows_behind_a_table_of_the_same_name() {
    for in_front in ["sa.t", "pg_temp.t"] {
        let mut e = Engine::new();
        run(
            &mut e,
            &[
                "CREATE SCHEMA sa",
                "CREATE TABLE public.t (id int PRIMARY KEY, v text)",
                "INSERT INTO public.t VALUES (1,'p1'),(2,'p2'),(3,'p3'),(4,'p4')",
            ],
        );
        freeze(&mut e, "t");
        run(
            &mut e,
            &[
                &format!("CREATE TABLE {in_front} (v text, id int PRIMARY KEY)"),
                &format!("INSERT INTO {in_front} VALUES ('f1',1),('f2',2),('f3',3),('f4',4)"),
            ],
        );
        if in_front == "sa.t" {
            freeze(&mut e, "sa\u{0}t");
            run(&mut e, &["SET search_path = sa, public"]);
        }
        reads_all(&mut e, "public.t", "p");
        reads_all(&mut e, "t", "f");
        run(
            &mut e,
            &[
                "UPDATE public.t SET v = 'new' WHERE id = 1",
                "DELETE FROM public.t WHERE id = 2",
            ],
        );
        let all = "SELECT id, v FROM public.t ORDER BY id";
        assert_eq!(rows(&mut e, all), "1 new, 3 p3, 4 p4", "{in_front}");
        reads_all(&mut e, "t", "f");
        run(
            &mut e,
            &[
                "UPDATE public.t SET v = 'p3 again' WHERE v = 'p3'",
                "DELETE FROM public.t WHERE v = 'new'",
            ],
        );
        assert_eq!(rows(&mut e, all), "3 p3 again, 4 p4", "{in_front}");
        reads_all(&mut e, "t", "f");
    }
}

/// SPG 9.1.0 ran these and left the frozen rows 1 and 2 as they were: it
/// looked for them in `sa.t`. Its log is replayed to the same rows.
#[test]
fn a_910_statement_replays_to_the_frozen_rows_910_left() {
    let mut e = Engine::new();
    run(
        &mut e,
        &[
            "CREATE SCHEMA sa",
            "CREATE TABLE public.t (id int PRIMARY KEY, v text)",
            "INSERT INTO public.t VALUES (1,'p1'),(2,'p2'),(3,'p3'),(4,'p4')",
            "CREATE TABLE sa.t (id int PRIMARY KEY, v text)",
            "INSERT INTO sa.t VALUES (1,'s1'),(2,'s2'),(3,'s3'),(4,'s4')",
        ],
    );
    freeze(&mut e, "t");
    freeze(&mut e, "sa\u{0}t");
    run(&mut e, &["SET search_path = sa, public"]);
    e.replay_as_older_release(true);
    run(
        &mut e,
        &[
            "UPDATE public.t SET v = 'changed' WHERE id = 1",
            "DELETE FROM public.t WHERE id = 2",
            "UPDATE public.t SET v = 'changed' WHERE id = 3",
        ],
    );
    e.replay_as_older_release(false);
    let all = "SELECT id, v FROM public.t ORDER BY id";
    assert_eq!(rows(&mut e, all), "1 p1, 2 p2, 3 changed, 4 p4");
    reads_all(&mut e, "t", "s");
}
