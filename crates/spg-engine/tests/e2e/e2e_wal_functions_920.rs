//! 9.2.0 — the WAL and server-control functions, as PostgreSQL 18.6 answers
//! them on a primary: the file-name functions answered NULL, the LSN
//! functions text, and several functions PG 18 does not have answered.

use spg_engine::{Engine, QueryResult};

fn rows(e: &mut Engine, sql: &str) -> Vec<String> {
    let QueryResult::Rows { rows, .. } =
        e.execute(sql).unwrap_or_else(|err| panic!("{sql}: {err}"))
    else {
        panic!("no rows for {sql}");
    };
    let cell = |v: &spg_storage::Value| match v {
        v if v.is_null() => String::new(),
        spg_storage::Value::Bool(b) => String::from(if *b { "t" } else { "f" }),
        v => spg_engine::eval::value_to_text(v),
    };
    let row = |r: &spg_storage::Row| r.values.iter().map(cell).collect::<Vec<_>>().join("|");
    rows.iter().map(row).collect()
}

#[test]
fn wal_file_names_are_read_from_an_lsn_as_pg_reads_them() {
    let mut e = Engine::new();
    let cases: &[(&str, &[&str])] = &[
        (
            "SELECT pg_walfile_name('0/0'), pg_walfile_name('0/1'), pg_walfile_name('0/1000000'), \
             pg_walfile_name('0/1000001'), pg_walfile_name('1/0'), pg_walfile_name('5/ABCDEF12')",
            &[
                "000000010000000000000000|000000010000000000000000|000000010000000000000001|\
               000000010000000000000001|000000010000000100000000|0000000100000005000000AB",
            ],
        ),
        (
            "SELECT * FROM pg_walfile_name_offset('0/1000000')",
            &["000000010000000000000001|0"],
        ),
        (
            "SELECT * FROM pg_walfile_name_offset('5/ABCDEF12')",
            &["0000000100000005000000AB|13496082"],
        ),
        (
            "SELECT pg_walfile_name_offset('0/1000000')",
            &["(000000010000000000000001,0)"],
        ),
        (
            "SELECT * FROM pg_split_walfile_name('0000000200000005000000AB')",
            &["1451|2"],
        ),
        (
            "SELECT pg_split_walfile_name('000000010000000000000001')",
            &["(1,1)"],
        ),
        ("SELECT pg_walfile_name(NULL)", &[""]),
        // a record of NULLs in FROM, NULL in a target list; a set of nothing
        ("SELECT * FROM pg_walfile_name_offset(NULL)", &["|"]),
        ("SELECT pg_walfile_name_offset(NULL)", &[""]),
        ("SELECT * FROM pg_split_walfile_name(NULL)", &["|"]),
        ("SELECT count(*) FROM pg_ls_replslotdir(NULL)", &["0"]),
        (
            "SELECT * FROM pg_split_walfile_name('0000000100000000000000ab')",
            &["171|1"],
        ),
        (
            "SELECT pg_last_wal_receive_lsn(), pg_last_wal_replay_lsn(), \
             pg_typeof(pg_current_wal_flush_lsn()), pg_typeof(pg_current_wal_insert_lsn())",
            &["||pg_lsn|pg_lsn"],
        ),
        (
            "SELECT pg_typeof(pg_current_wal_lsn()), pg_typeof(pg_switch_wal())",
            &["pg_lsn|pg_lsn"],
        ),
        ("SELECT pg_current_wal_lsn() >= '0/0'::pg_lsn", &["t"]),
        (
            "SELECT pg_typeof(pg_wal_lsn_diff('0/1000', '0/0')), pg_wal_lsn_diff('0/0', '0/1000')",
            &["numeric|-4096"],
        ),
        (
            "SELECT pg_wal_lsn_diff(pg_current_wal_lsn(), '0/0') >= 0",
            &["t"],
        ),
        ("SELECT pg_reload_conf()", &["t"]),
        ("SELECT pg_rotate_logfile()", &["f"]),
    ];
    for (sql, want) in cases {
        assert_eq!(rows(&mut e, sql), *want, "{sql}");
    }
    for (sql, want) in [
        (
            "SELECT * FROM pg_split_walfile_name('000000010000000500000AB')",
            r#"invalid WAL file name "000000010000000500000AB""#,
        ),
        (
            "SELECT pg_walfile_name('zz')",
            r#"invalid input syntax for type pg_lsn: "zz""#,
        ),
        (
            "SELECT pg_wal_lsn_diff('bogus', '0/0')",
            r#"invalid input syntax for type pg_lsn: "bogus""#,
        ),
        (
            "SELECT * FROM pg_walfile_name_offset('zz')",
            r#"invalid input syntax for type pg_lsn: "zz""#,
        ),
        (
            "SELECT count(*) FROM pg_ls_replslotdir('nosuch')",
            r#"replication slot "nosuch" does not exist"#,
        ),
        ("SELECT pg_promote()", "recovery is not in progress"),
        (
            "SELECT pg_ls_slru()",
            "function pg_ls_slru() does not exist",
        ),
        (
            "SELECT pg_snapshot()",
            "function pg_snapshot() does not exist",
        ),
        (
            "SELECT pg_last_xid()",
            "function pg_last_xid() does not exist",
        ),
        (
            "SELECT pg_import_snapshot('x')",
            "function pg_import_snapshot(unknown) does not exist",
        ),
        (
            "SELECT pg_rotate_logfile_v2()",
            "function pg_rotate_logfile_v2() does not exist",
        ),
    ] {
        let err = e.execute(sql).unwrap_err().to_string();
        assert!(err.contains(want), "{sql}: {err}");
    }
}
