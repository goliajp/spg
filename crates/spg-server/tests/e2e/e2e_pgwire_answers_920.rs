//! 9.2.0 — what PostgreSQL 18.6 answers, statement by statement, recorded
//! in `pg_answers/`: after each `> statement`, what it sends in order: a
//! row (`a | b`), a notice or an error (`! ERROR 42703@8 column …`, then its
//! DETAIL, HINT and CONTEXT), the command's tag (`= INSERT 0 1`). A
//! `> ~ statement` is only run.

use std::net::TcpStream;

use crate::common::ChildGuard;
use crate::e2e_error_position_900::{PgMessage, field, open, query};
use crate::e2e_table_locks_920::{spawn, unique_dir};

fn row(body: &[u8]) -> String {
    let cells = u16::from_be_bytes([body[0], body[1]]);
    let mut at = 2;
    let mut cell = || {
        let len = i32::from_be_bytes(body[at..at + 4].try_into().expect("a length"));
        at += 4;
        let Ok(len) = usize::try_from(len) else {
            return String::from("NULL");
        };
        at += len;
        String::from_utf8_lossy(&body[at - len..at]).into_owned()
    };
    let cells: Vec<String> = (0..cells).map(|_| cell()).collect();
    cells.join(" | ")
}

fn report(body: &[u8]) -> String {
    let get = |c| field(body, c);
    let place = get(b'P').map(|p| format!("@{p}")).unwrap_or_default();
    let mut out = format!(
        "! {} {}{place} {}",
        get(b'S').unwrap_or_default(),
        get(b'C').unwrap_or_default(),
        get(b'M').unwrap_or_default()
    );
    for (code, name) in [(b'D', "DETAIL"), (b'H', "HINT"), (b'W', "CONTEXT")] {
        if let Some(text) = get(code) {
            out.push_str(&format!(" {name}: {text}"));
        }
    }
    out
}

fn shown(m: &PgMessage) -> Option<String> {
    let line = match m.ty {
        b'D' => row(&m.body),
        b'E' | b'N' => report(&m.body),
        b'C' => {
            let tag = String::from_utf8_lossy(&m.body);
            format!("= {}", tag.trim_end_matches('\0'))
        }
        _ => return None,
    };
    Some(line.replace('\n', "\\n"))
}

fn answer(s: &mut TcpStream, sql: &str) -> String {
    let lines: Vec<String> = query(s, sql).iter().filter_map(shown).collect();
    lines.join("\n")
}

fn replay(recorded: &str) {
    let dir = unique_dir();
    let (child, addr) = spawn(&dir);
    let _guard = ChildGuard(child);
    let mut s = open(&addr);
    s.set_nodelay(true).expect("nodelay");
    let mut wrong = Vec::new();
    let mut asked = 0;
    for block in format!("\n{recorded}").split("\n> ").skip(1) {
        let (sql, want) = block.split_once('\n').unwrap_or((block, ""));
        if let Some(setup) = sql.strip_prefix("~ ") {
            answer(&mut s, setup);
            continue;
        }
        let got = answer(&mut s, sql);
        asked += 1;
        if got != want.trim_end_matches('\n') {
            wrong.push(format!("{sql}\n  want {want}\n  got  {got}"));
        }
    }
    assert!(asked > 0, "no statement was read");
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

macro_rules! recorded {
    ($($name:ident)*) => {$(
        #[test]
        fn $name() {
            replay(include_str!(concat!("pg_answers/", stringify!($name), ".txt")));
        }
    )*};
}

recorded! {
    object_names
    set_sequences
    set_targets
    set_values
    upserts
}
