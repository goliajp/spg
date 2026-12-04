//! 9.2.0 — `current_query()` answers the whole message the client sent, as
//! PostgreSQL 18.6 does: every statement of a multi-statement message, the
//! Parse text of an extended-protocol statement, and the same from inside a
//! trigger the statement fires. SPG answered an empty string, so an audit
//! trigger that stored it stored nothing. `pg_stat_activity.query` shows the
//! same text, and keeps it once the connection is idle; SPG showed an empty
//! string there. Expected values are PostgreSQL 18.6's.

use crate::e2e_error_position_900::send_msg;
use crate::e2e_table_locks_920::{connect, msg, ok, spawn, unique_dir};
use std::net::TcpStream;

/// Parse, Bind and Execute `sql` (unnamed, no parameters), then Sync: its
/// rows as `a|b|…`.
fn extended(s: &mut TcpStream, sql: &str) -> Vec<String> {
    let mut parse = b"\0".to_vec();
    parse.extend_from_slice(sql.as_bytes());
    parse.extend_from_slice(&[0, 0, 0]);
    send_msg(s, b'P', &parse);
    send_msg(s, b'B', &[0, 0, 0, 0, 0, 0, 0, 0]);
    send_msg(s, b'E', &[0, 0, 0, 0, 0]);
    send_msg(s, b'S', &[]);
    let mut rows = Vec::new();
    loop {
        let (ty, body) = msg(s);
        match ty {
            b'D' => {
                let (mut at, mut cells) = (2, Vec::new());
                for _ in 0..u16::from_be_bytes([body[0], body[1]]) {
                    let len = i32::from_be_bytes(body[at..at + 4].try_into().unwrap());
                    at += 4;
                    let len = usize::try_from(len).unwrap();
                    cells.push(String::from_utf8_lossy(&body[at..at + len]).into_owned());
                    at += len;
                }
                rows.push(cells.join("|"));
            }
            b'E' => panic!("{sql}: {}", String::from_utf8_lossy(&body)),
            b'Z' => return rows,
            _ => {}
        }
    }
}

#[test]
fn current_query_is_the_whole_client_message() {
    let dir = unique_dir();
    let (mut child, addr) = spawn(&dir);
    let mut s = connect(&addr);

    let sql = "select current_query();";
    assert_eq!(ok(&mut s, sql), vec![sql]);
    let sql = "SELECT   current_query()  ;   ";
    assert_eq!(ok(&mut s, sql), vec![sql]);
    // one message, three statements: the middle one answers all of it
    let sql = "select 'a' as a ; select current_query() as q ; select 'b' as b;";
    assert_eq!(ok(&mut s, sql), vec!["a", sql, "b"]);
    // the extended protocol: the Parse text as sent
    let sql = "select 1 as x, current_query() ";
    assert_eq!(extended(&mut s, sql), vec![format!("1|{sql}")]);

    for sql in [
        "create table audit_t (id int, q text)",
        "create table src_t (id int)",
        "create function trg_f() returns trigger language plpgsql as $$ \
         begin insert into audit_t values (new.id, current_query()); return new; end $$",
        "create trigger trg after insert on src_t for each row execute function trg_f()",
        "insert into src_t values (1);",
        "insert into src_t values (2) ; insert into src_t values (3);",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        ok(&mut s, "select id || '|' || q from audit_t order by id"),
        vec![
            "1|insert into src_t values (1);",
            "2|insert into src_t values (2) ; insert into src_t values (3);",
            "3|insert into src_t values (2) ; insert into src_t values (3);",
        ],
    );
    assert_eq!(
        ok(
            &mut s,
            "select query = current_query(), state from pg_stat_activity where pid = pg_backend_pid()"
        ),
        vec!["t|active"],
    );
    let _ = child.kill();
}

#[test]
fn an_idle_connection_shows_its_last_message() {
    let dir = unique_dir();
    let (mut child, addr) = spawn(&dir);
    let mut a = connect(&addr);
    let mut b = connect(&addr);
    let seen = |b: &mut TcpStream, a_pid: &str| {
        ok(
            b,
            &format!("select state, query from pg_stat_activity where pid = {a_pid}"),
        )
    };
    let a_pid = ok(&mut a, "select pg_backend_pid()").remove(0);

    let sql = "select 'idle-marker-' || 42 as m;";
    ok(&mut a, sql);
    assert_eq!(seen(&mut b, &a_pid), vec![format!("idle|{sql}")]);

    let sql = "select 'm1' as m ; select 'idle-multi' as m;";
    ok(&mut a, sql);
    assert_eq!(seen(&mut b, &a_pid), vec![format!("idle|{sql}")]);

    let sql = "select 'ext-idle' as m ";
    extended(&mut a, sql);
    assert_eq!(seen(&mut b, &a_pid), vec![format!("idle|{sql}")]);

    ok(&mut a, "begin;");
    let sql = "select 'in-tx' as m;";
    ok(&mut a, sql);
    assert_eq!(
        seen(&mut b, &a_pid),
        vec![format!("idle in transaction|{sql}")]
    );
    ok(&mut a, "commit;");
    let _ = child.kill();
}
