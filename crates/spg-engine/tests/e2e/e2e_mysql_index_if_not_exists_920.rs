//! 9.2.0 — in a MySQL session `CREATE INDEX IF NOT EXISTS` over a name SHOW
//! INDEX lists for the table does nothing and leaves a note, as in MariaDB
//! 12.3, whose syntax it is (MySQL 9.7.2 has none); SPG refused it with
//! `Duplicate key name`. Without `IF NOT EXISTS` such a name is still refused.

use spg_engine::{Engine, QueryResult};

pub(crate) fn mysql() -> Engine {
    let mut e = Engine::new();
    e.set_mysql_wire_session();
    e
}

pub(crate) fn run(e: &mut Engine, sqls: &[&str]) {
    for sql in sqls {
        e.execute(sql).unwrap_or_else(|err| panic!("{sql}: {err}"));
    }
}

/// Statements of a PostgreSQL session, between a MySQL session's.
pub(crate) fn run_pg(e: &mut Engine, sqls: &[&str]) {
    e.set_mysql_dialect(false);
    run(e, sqls);
    e.set_mysql_dialect(true);
}

pub(crate) fn refused(e: &mut Engine, sql: &str, text: &str) {
    let err = e.execute(sql).expect_err(sql).to_string();
    assert!(err.contains(text), "{sql}: {err}");
}

pub(crate) fn rows(e: &mut Engine, sql: &str) -> Vec<String> {
    let QueryResult::Rows { rows, .. } = e.execute(sql).unwrap_or_else(|x| panic!("{sql}: {x}"))
    else {
        panic!("{sql}: no rows")
    };
    (rows.iter())
        .map(|r| {
            let cells: Vec<_> = (r.values.iter())
                .map(spg_engine::eval::value_to_text)
                .collect();
            cells.join("|")
        })
        .collect()
}

/// The keys SHOW INDEX lists, `!` behind a unique one, a line for each column.
pub(crate) fn keys(e: &mut Engine, table: &str) -> Vec<String> {
    (rows(e, &format!("show index from {table}")).iter())
        .map(|r| {
            let cells: Vec<_> = r.split('|').collect();
            let unique = if cells[1] == "0" { "!" } else { "" };
            format!("{}{unique}", cells[2])
        })
        .collect()
}

fn notes(e: &Engine) -> Vec<String> {
    (e.mysql_warnings().iter())
        .map(|w| format!("{}|{}|{}", w.level, w.code, w.message))
        .collect()
}

const PLAIN: &str = "create table t (id int, a int, b int, c varchar(20), key k (a))";

/// How the table was made, and a name one of its keys is listed by.
const SHOWN: &[(&[&str], &str)] = &[
    (&[PLAIN], "k"),
    (&[PLAIN], "K"),
    (
        &["create table t (id int, a int, b int, unique key u (a))"],
        "u",
    ),
    (
        &["create table t (id int, a int, b int, unique key u (a))"],
        "U",
    ),
    (
        &[
            "create table t (id int, a int, b int)",
            "alter table t add unique key u (a)",
        ],
        "u",
    ),
    (&["create table t (id int, a int, b int, unique (a))"], "a"),
    (
        &["create table t (id int, a int, b int, constraint uq unique key k (a))"],
        "k",
    ),
    (
        &[
            "create table p (id int primary key)",
            "create table t (id int, a int, b int, constraint c1 foreign key (a) references p (id))",
        ],
        "c1",
    ),
    (
        &["create table t (id int, b int, c text, fulltext key fa (c))"],
        "fa",
    ),
    (
        &["create table t (id int, b int, c text, unique key up (c(5)))"],
        "up",
    ),
    (&[PLAIN, "alter table t rename index k to k2"], "k2"),
    (
        &["create temporary table t (a int, b int, d int, key k (a), unique key u (d))"],
        "K",
    ),
];

#[test]
fn a_taken_name_is_skipped_only_when_asked() {
    for (made, name) in SHOWN {
        let mut e = mysql();
        run(&mut e, made);
        let before = keys(&mut e, "t");
        for unique in ["", "unique "] {
            run(
                &mut e,
                &[&format!(
                    "create {unique}index if not exists `{name}` on t (b)"
                )],
            );
            let text = format!("Duplicate key name '{name}'");
            assert_eq!(notes(&e), [format!("Note|1061|{text}")], "{made:?}");
            assert_eq!(keys(&mut e, "t"), before, "{made:?}");
            let plain = format!("create {unique}index `{name}` on t (b)");
            refused(&mut e, &plain, &text);
            assert_eq!(keys(&mut e, "t"), before, "{made:?}");
        }
    }
    // the name is looked at before the columns, and a free one is built
    let mut e = mysql();
    run(&mut e, &[PLAIN, "create index if not exists k on t (zz)"]);
    assert_eq!(notes(&e), ["Note|1061|Duplicate key name 'k'"]);
    run(&mut e, &["create index if not exists a_2 on t (b)"]);
    assert_eq!(notes(&e), [""; 0]);
    assert_eq!(keys(&mut e, "t"), ["k", "a_2"]);
}

/// SHOW INDEX lists the primary key as `PRIMARY`, not by its written name.
#[test]
fn the_primary_keys_written_name_is_still_refused() {
    let mut e = mysql();
    run(
        &mut e,
        &["create table t (id int, a int, constraint pk_t primary key (id))"],
    );
    for name in ["pk_t", "PK_T"] {
        let sql = format!("create unique index if not exists `{name}` on t (a)");
        refused(&mut e, &sql, &format!("Duplicate key name '{name}'"));
        assert_eq!(notes(&e), [""; 0], "{name}");
        assert_eq!(keys(&mut e, "t"), ["PRIMARY!"], "{name}");
    }
}

/// SHOW INDEX does not list the name, but an index is stored by it.
#[test]
fn a_name_storage_holds_is_refused_not_skipped() {
    let mut e = mysql();
    run(
        &mut e,
        &[
            "create table t (id int primary key, a int, b int, unique key u (a))",
            "create table n (id int, a int, b int, constraint pk_n primary key (id))",
            "create table m0 (id int, a int, b int, unique key u (a))",
            "rename table m0 to m",
            "create table w (id int, a int, b int, unique key u (a, b))",
        ],
    );
    let probe = (e.catalog().get("w").unwrap().indices().iter())
        .find(|i| i.constraint_internal || i.constraint_backing)
        .map(|i| i.name.clone())
        .unwrap();
    for (table, name) in [
        ("t", "t_a_key"),
        ("t", "T_A_KEY"),
        ("t", "t_pkey"),
        ("n", "n_id_pkey"),
        ("m", "m0_a_key"),
        ("w", probe.as_str()),
    ] {
        let before = keys(&mut e, table);
        for asked in ["", "if not exists "] {
            let sql = format!("create index {asked}`{name}` on {table} (b)");
            refused(&mut e, &sql, &format!("Duplicate key name '{name}'"));
        }
        assert_eq!(keys(&mut e, table), before);
    }
    // a key the other port left unnamed is listed by its generated name
    run_pg(&mut e, &["create table t3 (a int, b int, unique (a, b))"]);
    let listed = ["t3_a_b_key!", "t3_a_b_key!"];
    assert_eq!(keys(&mut e, "t3"), listed);
    run(&mut e, &["create index if not exists t3_a_b_key on t3 (b)"]);
    assert_eq!(notes(&e), ["Note|1061|Duplicate key name 't3_a_b_key'"]);
    let plain = "create index t3_a_b_key on t3 (b)";
    refused(&mut e, plain, "Duplicate key name 't3_a_b_key'");
    assert_eq!(keys(&mut e, "t3"), listed);
}

#[test]
fn primary_is_a_shown_name() {
    let mut e = mysql();
    run(
        &mut e,
        &["create table t (id int primary key, a int, b int)"],
    );
    for name in ["PRIMARY", "primary"] {
        let skipped = format!("create unique index if not exists `{name}` on t (b)");
        run(&mut e, &[&skipped]);
        let text = format!("Duplicate key name '{name}'");
        assert_eq!(notes(&e), [format!("Note|1061|{text}")]);
    }
    assert_eq!(keys(&mut e, "t"), ["PRIMARY!"]);
}

/// A replayed log and a routine take the path a client's statement takes.
#[test]
fn a_logs_statement_is_skipped_as_a_clients() {
    let mut e = mysql();
    run(
        &mut e,
        &["create table t (id int primary key, a int, b int, key k (a))"],
    );
    for skipped in [
        "create unique index if not exists PRIMARY on t (b)",
        "create index if not exists `K` on t (b)",
    ] {
        spg_engine::replaying_committed(|| run(&mut e, &[skipped]));
        assert_eq!(keys(&mut e, "t"), ["PRIMARY!", "k"]);
    }
    let plain = "create index `K` on t (b)";
    spg_engine::replaying_committed(|| refused(&mut e, plain, "Duplicate key name"));
    assert_eq!(keys(&mut e, "t"), ["PRIMARY!", "k"]);
    spg_engine::replaying_committed(|| run(&mut e, &["create index if not exists k2 on t (b)"]));
    assert_eq!(keys(&mut e, "t"), ["PRIMARY!", "k", "k2"]);
}

#[test]
fn a_routine_skips_as_its_caller_does() {
    let mut e = mysql();
    for (t, p) in [("t", "p"), ("t2", "p2")] {
        run_pg(
            &mut e,
            &[
                &format!("create table {t} (id int primary key, a int)"),
                &format!("create index k on {t} (a)"),
                &format!(
                    "create procedure {p}() language sql as $$ \
                     create index if not exists k on {t} (a); insert into {t} values (1, 1) $$"
                ),
            ],
        );
    }
    run(&mut e, &["call p()"]);
    spg_engine::replaying_committed(|| run(&mut e, &["call p2()"]));
    for t in ["t", "t2"] {
        assert_eq!(rows(&mut e, &format!("select * from {t}")), ["1|1"]);
        assert_eq!(keys(&mut e, t), ["PRIMARY!", "k"]);
    }
}

#[test]
fn a_skipped_statement_commits_as_any_create_index() {
    for (kind, name) in [("", "k"), ("temporary ", "K")] {
        let mut e = mysql();
        run(
            &mut e,
            &[
                &format!("create {kind}table t (a int, key k (a))"),
                "start transaction",
                "insert into t values (1)",
                &format!("create index if not exists `{name}` on t (a)"),
                "rollback",
            ],
        );
        assert_eq!(rows(&mut e, "select a from t"), ["1"], "{kind}");
    }
}

#[test]
fn a_partitioned_table_of_the_other_port() {
    let mut e = mysql();
    run_pg(
        &mut e,
        &[
            "create table pt (a int, b int) partition by hash (a)",
            "create table pt0 partition of pt for values with (modulus 1, remainder 0)",
            "create index k on pt (b)",
        ],
    );
    let listed = "select tablename, indexname from pg_indexes \
                  where tablename in ('pt', 'pt0') order by 1, 2";
    run(&mut e, &["create index if not exists `K` on pt (b)"]);
    assert_eq!(notes(&e), ["Note|1061|Duplicate key name 'K'"]);
    assert_eq!(keys(&mut e, "pt"), ["k"]);
    e.set_mysql_dialect(false);
    assert_eq!(rows(&mut e, listed), ["pt|k", "pt0|pt0_b_idx"]);
}

/// PostgreSQL's port folds an unquoted name only: another case is another
/// index, and the same name is its NOTICE.
#[test]
fn a_postgres_session_keeps_its_own_rule() {
    let mut e = Engine::new();
    for sql in [
        "create table t (id int primary key, s text)",
        "create index by_id on t (id)",
        "create index if not exists \"BY_ID\" on t (s)",
        "create index if not exists by_id on t (s)",
    ] {
        e.execute(sql).unwrap_or_else(|err| panic!("{sql}: {err}"));
    }
    let notices: Vec<_> = (e.take_notices().into_iter()).map(|n| n.message).collect();
    assert_eq!(notices, ["relation \"by_id\" already exists, skipping"]);
    let t = e.catalog().get("t").unwrap();
    let names: Vec<_> = t.indices().iter().map(|i| i.name.as_str()).collect();
    assert!(names.contains(&"by_id") && names.contains(&"BY_ID"));
}

/// The note names the key as written, a dot in it included.
#[test]
fn the_note_keeps_a_dotted_name() {
    let mut e = Engine::new();
    e.set_mysql_wire_session();
    for sql in [
        "create table t (id int primary key, a int)",
        "create index `a.b` on t (a)",
        "create index if not exists `a.b` on t (a)",
    ] {
        e.execute(sql).unwrap_or_else(|err| panic!("{sql}: {err}"));
    }
    let notes: Vec<_> = (e.mysql_warnings().iter())
        .map(|w| w.message.as_str())
        .collect();
    assert_eq!(notes, ["Duplicate key name 'a.b'"]);
}

/// A statement that finds its index there leaves the order of the
/// keys, which decides the one a duplicate is reported for.
#[test]
fn a_skipped_statement_leaves_the_order_of_the_keys() {
    let mut e = Engine::new();
    e.set_mysql_wire_session();
    for sql in [
        "create table x (a int, c int, d int, unique (a))",
        "create unique index ux on x (c)",
        "alter table x add primary key (c, d)",
        "insert into x values (1, 1, 1)",
    ] {
        e.execute(sql).unwrap_or_else(|err| panic!("{sql}: {err}"));
    }
    e.execute("create index if not exists ux on x (a)").unwrap();
    let order = &e.catalog().get("x").unwrap().schema().mysql_key_order;
    assert_eq!(order[..], ["PRIMARY", "a", "ux"]);
    let err = e.execute("insert into x values (1, 1, 2)").unwrap_err();
    assert!(err.to_string().contains("x.a"), "{err}");
}

/// An index that is made sorts the keys: the one over a NOT NULL column
/// comes before the nullable one, as in MySQL 9.7.2.
#[test]
fn an_index_made_if_absent_sorts_the_keys() {
    let mut e = Engine::new();
    e.set_mysql_wire_session();
    for sql in [
        "create table t (a int, b int not null, unique ua (a))",
        "create unique index if not exists ub on t (b)",
        "insert into t values (1, 1)",
    ] {
        e.execute(sql).unwrap_or_else(|err| panic!("{sql}: {err}"));
    }
    let err = e.execute("insert into t values (1, 1)").unwrap_err();
    assert!(err.to_string().contains("t.ub"), "{err}");
}
