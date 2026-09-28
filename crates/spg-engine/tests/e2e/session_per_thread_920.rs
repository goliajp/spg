//! 9.2.0 — a session belongs to the thread acting for it.
//!
//! One engine serves every connection of a server. Until 9.2.0 it held
//! ONE installed session: a connection installed its own, released the
//! engine lock, and executed under a later acquisition — by which time
//! another connection could have installed theirs. Measured on the
//! published 9.1.0 with two groups of clients on different search paths:
//! of 1,922 concurrent autocommit INSERTs, 1,301 landed in the other
//! group's schema, and SELECTs counted the other schema's rows.
//!
//! Each test runs two "connections" on two threads over one engine, and
//! orders their steps with channels: A sets its session up, B switches to
//! its own, then A runs WITHOUT announcing itself again. With one
//! installed session that last step runs as B, deterministically.

use spg_engine::{Engine, EngineError, QueryResult, TxId};
use std::sync::mpsc;
use std::sync::{Arc, RwLock};
use std::thread;

type Reply = Result<QueryResult, EngineError>;

enum Op {
    Write(&'static str),
    WriteIn(&'static str, u64),
    Read(&'static str),
}

/// A connection: a thread that acted for session `id` once, when it
/// started, and then runs whatever it is sent.
struct Conn {
    tx: mpsc::Sender<(Op, mpsc::Sender<Reply>)>,
}

impl Conn {
    fn open(engine: &Arc<RwLock<Engine>>, id: u32) -> Self {
        let (tx, rx) = mpsc::channel::<(Op, mpsc::Sender<Reply>)>();
        let engine = Arc::clone(engine);
        let (ready_tx, ready_rx) = mpsc::channel();
        thread::spawn(move || {
            engine.write().expect("lock").set_current_session(id);
            ready_tx.send(()).expect("ready");
            for (op, reply) in rx {
                let out = match op {
                    Op::Write(sql) => engine.write().expect("lock").execute(sql),
                    Op::WriteIn(sql, tx) => engine.write().expect("lock").execute_in(sql, TxId(tx)),
                    Op::Read(sql) => engine.read().expect("lock").execute_readonly(sql),
                };
                let _ = reply.send(out); // the test may have stopped listening
            }
        });
        ready_rx.recv().expect("connection thread started");
        Self { tx }
    }

    fn run(&self, op: Op) -> Reply {
        let (reply_tx, reply_rx) = mpsc::channel();
        self.tx.send((op, reply_tx)).expect("connection alive");
        reply_rx.recv().expect("connection replied")
    }

    fn ok(&self, op: Op) {
        if let Err(e) = self.run(op) {
            panic!("statement failed: {e:?}");
        }
    }

    fn scalar(&self, op: Op) -> String {
        match self.run(op) {
            Ok(QueryResult::Rows { rows, .. }) => format!("{:?}", rows[0].values[0]),
            other => panic!("expected one row, got {other:?}"),
        }
    }
}

fn two_schemas() -> Arc<RwLock<Engine>> {
    let mut e = Engine::new();
    e.execute("CREATE SCHEMA s1").expect("schema");
    e.execute("CREATE TABLE public.t (id INT)")
        .expect("public.t");
    e.execute("CREATE TABLE s1.t (id INT)").expect("s1.t");
    e.execute("INSERT INTO public.t VALUES (1), (2)")
        .expect("seed public");
    e.execute("INSERT INTO s1.t VALUES (1)").expect("seed s1");
    Arc::new(RwLock::new(e))
}

/// Counted from the test's own thread, which acts for session 0 and has
/// the default search path, so `table` must be written schema-qualified.
fn count_in(engine: &Arc<RwLock<Engine>>, table: &str) -> String {
    let sql = format!("SELECT count(*) FROM {table}");
    match engine.read().expect("lock").execute_readonly(&sql) {
        Ok(QueryResult::Rows { rows, .. }) => format!("{:?}", rows[0].values[0]),
        other => panic!("count failed: {other:?}"),
    }
}

#[test]
fn a_write_runs_in_its_own_session_after_another_thread_switched() {
    let engine = two_schemas();
    let a = Conn::open(&engine, 1);
    a.ok(Op::Write("SET search_path = s1"));
    let _b = Conn::open(&engine, 2);
    a.ok(Op::Write("INSERT INTO t VALUES (10)"));
    assert_eq!(
        count_in(&engine, "s1.t"),
        "BigInt(2)",
        "A's INSERT belongs in s1.t"
    );
    assert_eq!(
        count_in(&engine, "public.t"),
        "BigInt(2)",
        "public.t must be untouched"
    );
}

#[test]
fn a_read_under_the_shared_lock_resolves_in_its_own_session() {
    let engine = two_schemas();
    let a = Conn::open(&engine, 1);
    a.ok(Op::Write("SET search_path = s1"));
    let _b = Conn::open(&engine, 2);
    assert_eq!(
        a.scalar(Op::Read("SELECT count(*) FROM t")),
        a.scalar(Op::Read("SELECT count(*) FROM s1.t")),
        "A reads its own schema's t"
    );
}

#[test]
fn a_read_only_transaction_stays_read_only_while_another_session_runs() {
    let engine = two_schemas();
    let a = Conn::open(&engine, 1);
    a.ok(Op::WriteIn("BEGIN READ ONLY", 11));
    let b = Conn::open(&engine, 2);
    b.ok(Op::WriteIn("SELECT 1", 12));
    let err = a
        .run(Op::WriteIn("INSERT INTO public.t VALUES (99)", 11))
        .expect_err("a write inside a READ ONLY transaction must be refused");
    assert!(
        format!("{err:?}")
            .to_ascii_lowercase()
            .contains("read-only"),
        "refused for being read-only, got {err:?}"
    );
}

#[test]
fn one_sessions_time_zone_is_not_anothers() {
    let engine = two_schemas();
    let a = Conn::open(&engine, 1);
    a.ok(Op::Write("SET TIME ZONE 'Asia/Tokyo'"));
    let b = Conn::open(&engine, 2);
    b.ok(Op::Write("SET TIME ZONE 'UTC'"));
    assert_eq!(a.scalar(Op::Read("SHOW timezone")), "Text(\"Asia/Tokyo\")");
    assert_eq!(b.scalar(Op::Read("SHOW timezone")), "Text(\"UTC\")");
}
