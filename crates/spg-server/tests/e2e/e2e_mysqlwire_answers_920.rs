//! 9.2.0 — what MySQL 9.7 answers, statement by statement, recorded in
//! `mysql_answers/`: after each `> statement`, its rows (`a | b`), or its
//! error (`! 1366 Incorrect integer value…`), then its warnings
//! (`! Warning 1265 …`). A `> ~ statement` is only run.

use std::net::TcpStream;

use crate::e2e_mysqlwire_query::{
    auth_open_mode_with_db, err_parts, query_rows, read_packet, read_rows, send_query, spawn,
};

fn lines(rows: Vec<Vec<Option<String>>>) -> Vec<String> {
    let row = |r: Vec<Option<String>>| {
        let cells: Vec<String> = r
            .into_iter()
            .map(|c| c.map_or_else(|| "NULL".into(), |c| c.replace('\n', "\\n")))
            .collect();
        cells.join(" | ")
    };
    rows.into_iter().map(row).collect()
}

fn answer(s: &mut TcpStream, sql: &str) -> String {
    send_query(s, sql);
    let (_seq, first) = read_packet(s);
    let mut out = match first[0] {
        0x00 => Vec::new(),
        0xff => {
            let (code, _, message) = err_parts(&first);
            return format!("! {code} {message}");
        }
        _ => lines(read_rows(s, &first)),
    };
    for w in query_rows(s, "show warnings") {
        let w: Vec<String> = w.into_iter().flatten().collect();
        out.push(format!("! {}", w.join(" ")));
    }
    out.join("\n")
}

fn replay(recorded: &str) {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode_with_db(&addr, "answers");
    // neither a packet nor a commit waits
    s.set_nodelay(true).expect("nodelay");
    answer(&mut s, "set autocommit = 0");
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
            replay(include_str!(concat!("mysql_answers/", stringify!($name), ".txt")));
        }
    )*};
}

recorded! {
    alter_table
    bare_names
    binary_reads
    databases
    division
    expr_text
    generated
    implicit_commits
    insert_counts
    invisible
    json_casts
    lobs
    mixed_picks
    set_defaults
    store_defaults
    store_members
    store_numbers
    store_temporal
    store_types
    table_clauses
    table_rules
    table_rules2
    table_text
    truths
    tx_writes
    years
}
