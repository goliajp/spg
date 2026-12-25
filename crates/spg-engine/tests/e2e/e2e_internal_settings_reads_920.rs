//! 9.2.0 — an expression that reads one of the settings the engine keeps for
//! itself answers the same wherever it stands in a statement: a program the
//! engine is embedded in reads the database it named, a statement a log
//! replays reads any, and a server's client none (42704, nothing written).

use spg_engine::{Engine, QueryResult, replaying_committed};

/// What a statement needs (`$n` the setting, `$v` its value), the statement,
/// a query of what it left, and the query's answer.
struct Case {
    setup: &'static [&'static str],
    run: &'static str,
    left: &'static str,
    answer: &'static str,
}

const fn case(
    setup: &'static [&'static str],
    run: &'static str,
    left: &'static str,
    answer: &'static str,
) -> Case {
    Case {
        setup,
        run,
        left,
        answer,
    }
}

const T: &str = "CREATE TABLE t (id int, db text)";
const ONE: &str = "INSERT INTO t VALUES (1, 'old')";
const K: &str = "CREATE TABLE k (id int PRIMARY KEY, db text)";
const K_ONE: &str = "INSERT INTO k VALUES (1, 'old')";
const F: &str = "CREATE FUNCTION f(i int) RETURNS text LANGUAGE sql IMMUTABLE \
                 AS 'SELECT current_setting(''$n'')'";
const T_ROWS: &str = "SELECT string_agg(id || '=' || db, ',' ORDER BY id) FROM t";
const K_ROWS: &str = "SELECT string_agg(id || '=' || db, ',' ORDER BY id) FROM k";

const CASES: &[Case] = &[
    // the rows of a VALUES list
    case(
        &[T, ONE],
        "INSERT INTO t VALUES (2, current_setting('$n'))",
        T_ROWS,
        "1=old,2=$v",
    ),
    case(
        &[T, ONE],
        "INSERT INTO t VALUES (2, 'b'), (3, upper(current_setting('$n')) || '!')",
        "SELECT lower(db) FROM t WHERE id = 3",
        "$v!",
    ),
    case(
        &[T, ONE],
        "INSERT INTO t SELECT 2, current_setting('$n')",
        T_ROWS,
        "1=old,2=$v",
    ),
    case(
        &[T, ONE, F],
        "INSERT INTO t VALUES (2, f(1))",
        T_ROWS,
        "1=old,2=$v",
    ),
    case(
        &[T, ONE],
        "INSERT INTO t VALUES (2, 'b') RETURNING current_setting('$n')",
        T_ROWS,
        "1=old,2=b",
    ),
    // on conflict
    case(
        &[K, K_ONE],
        "INSERT INTO k VALUES (1, 'x') ON CONFLICT (id) DO UPDATE SET db = current_setting('$n')",
        K_ROWS,
        "1=$v",
    ),
    case(
        &[K, K_ONE],
        "INSERT INTO k VALUES (1, 'x') ON CONFLICT (id) DO UPDATE SET db = 'new' \
         WHERE current_setting('$n') = '$v'",
        K_ROWS,
        "1=new",
    ),
    // update and delete
    case(
        &[T, ONE],
        "UPDATE t SET db = current_setting('$n')",
        T_ROWS,
        "1=$v",
    ),
    case(
        &[T, ONE],
        "UPDATE t SET db = 'new' WHERE current_setting('$n') = '$v'",
        T_ROWS,
        "1=new",
    ),
    case(
        &[T, ONE],
        "DELETE FROM t WHERE current_setting('$n') = '$v'",
        "SELECT count(*) FROM t",
        "0",
    ),
    case(
        &[T, ONE, K, K_ONE],
        "DELETE FROM t WHERE current_setting('$n') = '$v' \
         AND EXISTS (SELECT 1 FROM k WHERE k.id = t.id)",
        "SELECT count(*) FROM t",
        "0",
    ),
    // merge
    case(
        &[T, ONE, K, K_ONE],
        "MERGE INTO t USING k ON t.id = k.id \
         WHEN MATCHED AND current_setting('$n') = '$v' THEN UPDATE SET db = 'new'",
        T_ROWS,
        "1=new",
    ),
    case(
        &[T, ONE, K, K_ONE],
        "MERGE INTO t USING k ON t.id = k.id \
         WHEN MATCHED THEN UPDATE SET db = current_setting('$n')",
        T_ROWS,
        "1=$v",
    ),
    case(
        &[T, K, K_ONE],
        "MERGE INTO t USING k ON t.id = k.id \
         WHEN NOT MATCHED THEN INSERT VALUES (k.id, current_setting('$n'))",
        T_ROWS,
        "1=$v",
    ),
    // what a table keeps
    case(
        &["CREATE TABLE t (id int, db text DEFAULT current_setting('$n'))"],
        "INSERT INTO t (id) VALUES (2)",
        T_ROWS,
        "2=$v",
    ),
    case(
        &["CREATE TABLE t (id int, db text DEFAULT current_setting('$n'))"],
        "INSERT INTO t VALUES (2, DEFAULT)",
        T_ROWS,
        "2=$v",
    ),
    case(
        &[T, ONE],
        "ALTER TABLE t ADD COLUMN b text DEFAULT current_setting('$n')",
        "SELECT count(*) FROM t",
        "1",
    ),
    case(
        &["CREATE TABLE t (id int, db text CHECK (db <> current_setting('$n')))"],
        "INSERT INTO t VALUES (2, 'b')",
        T_ROWS,
        "2=b",
    ),
    case(
        &[
            "CREATE DOMAIN d AS text CHECK (VALUE <> current_setting('$n'))",
            "CREATE TABLE t (id int, db d)",
        ],
        "INSERT INTO t VALUES (2, 'b')",
        T_ROWS,
        "2=b",
    ),
    case(
        &[
            F,
            "CREATE TABLE t (id int, db text GENERATED ALWAYS AS (f(id)) STORED)",
        ],
        "INSERT INTO t (id) VALUES (2)",
        T_ROWS,
        "2=$v",
    ),
    case(
        &[
            T,
            "CREATE FUNCTION g() RETURNS trigger LANGUAGE plpgsql \
             AS $$ BEGIN NEW.db := current_setting('$n'); RETURN NEW; END $$",
            "CREATE TRIGGER g BEFORE INSERT ON t FOR EACH ROW EXECUTE FUNCTION g()",
        ],
        "INSERT INTO t VALUES (2, 'b')",
        T_ROWS,
        "2=$v",
    ),
    // partitions
    case(
        &[
            "CREATE TABLE t (id int, at timestamptz) PARTITION BY RANGE (at)",
            "CREATE TABLE t_1 PARTITION OF t FOR VALUES FROM ('2026-01-01') TO ('2026-02-01')",
        ],
        "INSERT INTO t VALUES (2, ('2026-01-0' || length(current_setting('$n')))::timestamptz)",
        "SELECT count(*) FROM t_1",
        "1",
    ),
    case(
        &["CREATE TABLE t (id int, at timestamptz) PARTITION BY RANGE (at)"],
        "CREATE TABLE t_1 PARTITION OF t FOR VALUES FROM ('2026-01-01') \
         TO (('2026-02-0' || length(current_setting('$n')))::timestamptz)",
        "SELECT count(*) FROM pg_class WHERE relname = 't_1'",
        "1",
    ),
];

/// Reads: the query and its answer.
const QUERIES: &[(&[&str], &str, &str)] = &[
    (&[T, ONE], "SELECT current_setting('$n') FROM t", "$v"),
    (
        &[T, ONE],
        "SELECT current_setting('$n') FROM t ORDER BY id",
        "$v",
    ),
    (
        &[T, ONE],
        "SELECT current_setting('$n') FROM t ORDER BY db, id DESC",
        "$v",
    ),
    (
        &[T, ONE],
        "SELECT db FROM t WHERE current_setting('$n') = '$v' ORDER BY id",
        "old",
    ),
    (
        &[T, ONE],
        "SELECT db FROM t ORDER BY current_setting('$n')",
        "old",
    ),
    (
        &[T, ONE],
        "SELECT max(current_setting('$n')) FROM t GROUP BY id",
        "$v",
    ),
    (
        &[T, ONE, K, K_ONE],
        "SELECT current_setting('$n') FROM t JOIN k ON t.id = k.id ORDER BY t.id",
        "$v",
    ),
    (
        &[
            T,
            ONE,
            "CREATE VIEW v AS SELECT id, current_setting('$n') AS s FROM t",
        ],
        "SELECT s FROM v ORDER BY id",
        "$v",
    ),
    (&[T, ONE, F], "SELECT f(id) FROM t ORDER BY id", "$v"),
];

const HOST: (&str, &str) = ("spg.database", "x1");
const LOGGED: (&str, &str) = ("__spg_session_user", "su");

fn said(sql: &str, name: (&str, &str)) -> String {
    sql.replace("$n", name.0).replace("$v", name.1)
}

fn ask(e: &mut Engine, sql: &str) -> Result<String, String> {
    match e.execute(sql) {
        Err(err) => {
            let (code, msg) = spg_engine::sqlstate::error_to_wire(&err);
            Err(format!("{code} {msg}"))
        }
        Ok(QueryResult::Rows { rows, .. }) => Ok(rows
            .iter()
            .map(|r| spg_engine::eval::value_to_text(&r.values[0]))
            .collect::<Vec<_>>()
            .join(";")),
        Ok(_) => Ok(String::new()),
    }
}

fn ok(e: &mut Engine, sql: &str) -> String {
    ask(e, sql).unwrap_or_else(|m| panic!("{sql}: {m}"))
}

/// The program the engine is embedded in, on the database it named.
fn host() -> Engine {
    host_on("x1")
}

fn host_on(database: &str) -> Engine {
    let mut e = Engine::new();
    ok(&mut e, "CREATE DATABASE x1");
    ok(&mut e, &format!("SET spg.database = '{database}'"));
    e
}

/// `su`, a superuser who logged in with a password.
fn client() -> Engine {
    client_on("x1")
}

fn client_on(database: &str) -> Engine {
    let mut e = Engine::new();
    ok(&mut e, "CREATE DATABASE x1");
    ok(&mut e, "CREATE ROLE su SUPERUSER LOGIN PASSWORD 'pw'");
    e.set_serves_clients();
    e.set_session_user("su");
    e.set_session_authenticated();
    e.set_session_database(database);
    e
}

/// The setup, as a log holds it.
fn prepare(e: &mut Engine, setup: &[&str], name: (&str, &str)) {
    replaying_committed(|| {
        for sql in setup {
            ok(e, &said(sql, name));
        }
    });
}

/// Every difference is told, not the first alone.
fn all_well(wrong: &[String]) {
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

fn differs(wrong: &mut Vec<String>, sql: &str, got: Result<String, String>, want: &str) {
    if got.as_deref() != Ok(want) {
        wrong.push(format!("{sql}: {got:?}, not {want}"));
    }
}

#[test]
fn an_embedding_program_reads_its_database_in_every_place() {
    let mut wrong = Vec::new();
    for c in CASES {
        let mut e = host();
        prepare(&mut e, c.setup, HOST);
        let run = said(c.run, HOST);
        match ask(&mut e, &run) {
            Err(m) => wrong.push(format!("{run}: {m}")),
            Ok(_) => {
                let left = ask(&mut e, &said(c.left, HOST));
                differs(&mut wrong, &run, left, &said(c.answer, HOST));
            }
        }
    }
    for (setup, sql, want) in QUERIES {
        let mut e = host();
        prepare(&mut e, setup, HOST);
        let sql = said(sql, HOST);
        let got = ask(&mut e, &sql);
        differs(&mut wrong, &sql, got, &said(want, HOST));
    }
    all_well(&wrong);
}

#[test]
fn a_logged_statement_reads_any_of_them_in_every_place() {
    let mut wrong = Vec::new();
    for c in CASES {
        for name in [LOGGED, HOST] {
            let mut e = client();
            prepare(&mut e, c.setup, name);
            let run = said(c.run, name);
            match replaying_committed(|| ask(&mut e, &run)) {
                Err(m) => wrong.push(format!("{run}: {m}")),
                Ok(_) => {
                    let left = ask(&mut e, &said(c.left, name));
                    differs(&mut wrong, &run, left, &said(c.answer, name));
                }
            }
        }
    }
    for (setup, sql, want) in QUERIES {
        let mut e = client();
        prepare(&mut e, setup, LOGGED);
        let sql = said(sql, LOGGED);
        let got = replaying_committed(|| ask(&mut e, &sql));
        differs(&mut wrong, &sql, got, &said(want, LOGGED));
    }
    all_well(&wrong);
}

#[test]
fn a_client_reads_none_and_writes_nothing() {
    let mut wrong = Vec::new();
    let mut refused = |e: &mut Engine, sql: &str, name: (&str, &str)| {
        let got = ask(e, sql);
        let want = format!("42704 unrecognized configuration parameter \"{}\"", name.0);
        if !matches!(&got, Err(m) if m.contains(&want)) {
            wrong.push(format!("{sql}: {got:?}"));
        }
    };
    let mut written = Vec::new();
    for name in [LOGGED, HOST] {
        for c in CASES {
            let mut e = client();
            prepare(&mut e, c.setup, name);
            let left = said(c.left, name);
            let before = ask(&mut e, &left);
            refused(&mut e, &said(c.run, name), name);
            let after = ask(&mut e, &left);
            if before != after {
                written.push(format!("{}: {before:?}, then {after:?}", c.run));
            }
        }
        for (setup, sql, _) in QUERIES {
            let mut e = client();
            prepare(&mut e, setup, name);
            refused(&mut e, &said(sql, name), name);
        }
    }
    all_well(&wrong);
    all_well(&written);
}

/// Rows of the cold tier are met by a walk of its own. A freeze names its
/// index as the first database does.
#[test]
fn a_where_over_cold_rows_reads_as_any_other() {
    const FIRST: (&str, &str) = ("spg.database", "spg");
    const ROWS: &str =
        "SELECT coalesce(string_agg(id || '=' || db, ',' ORDER BY id), 'none') FROM k";
    let frozen = |mut e: Engine, name| {
        prepare(&mut e, &[K, K_ONE, "INSERT INTO k VALUES (2, 'b')"], name);
        e.freeze_oldest_to_cold("k", "k_pkey", 1).unwrap();
        e
    };
    let where_ = " WHERE id < 5 AND current_setting('$n') = '$v'";
    for sql in ["UPDATE k SET db = 'new'", "DELETE FROM k"] {
        let left = if sql.starts_with('U') {
            "1=new,2=new"
        } else {
            "none"
        };
        let mut e = frozen(host_on(FIRST.1), FIRST);
        ok(&mut e, &said(&format!("{sql}{where_}"), FIRST));
        assert_eq!(ok(&mut e, ROWS), left, "{sql}, embedded");

        let mut e = frozen(client_on(FIRST.1), LOGGED);
        let logged = said(&format!("{sql}{where_}"), LOGGED);
        replaying_committed(|| ok(&mut e, &logged));
        assert_eq!(ok(&mut e, ROWS), left, "{sql}, replayed");

        let mut e = frozen(client_on(FIRST.1), LOGGED);
        let err = ask(&mut e, &logged).unwrap_err();
        assert!(err.starts_with("42704"), "{sql}: {err}");
        assert_eq!(ok(&mut e, ROWS), "1=old,2=b", "{sql}, a client");
    }
}

/// A policy is read for a role it binds, which a superuser is not.
#[test]
fn a_policy_reads_as_any_other_expression() {
    let policed = |mut e: Engine, name| {
        prepare(
            &mut e,
            &[
                T,
                ONE,
                "CREATE ROLE eve",
                "GRANT ALL ON t TO eve",
                "ALTER TABLE t ENABLE ROW LEVEL SECURITY",
                "CREATE POLICY p ON t USING (current_setting('$n') = '$v')",
                "SET ROLE eve",
            ],
            name,
        );
        e
    };
    let read = "SELECT db FROM t";
    let mut e = policed(host(), HOST);
    assert_eq!(ok(&mut e, read), "old");

    let mut e = policed(client(), LOGGED);
    replaying_committed(|| assert_eq!(ok(&mut e, read), "old"));

    let mut e = policed(client(), LOGGED);
    let err = ask(&mut e, read).unwrap_err();
    assert!(err.starts_with("42704"), "{err}");
}
