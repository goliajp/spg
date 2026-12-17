//! 9.2.0 — two statements `mysqldump` 9.7.4 sends before it reads a table,
//! which SPG refused as syntax errors: a SET whose assignments each name a
//! scope, and SHOW TABLE STATUS.

use spg_engine::Engine;

use super::e2e_mysql_zero_dates_920::{rows, run};

fn mysql() -> Engine {
    let mut e = Engine::new();
    e.set_mysql_wire_session();
    e
}

#[test]
fn each_assignment_of_a_set_may_name_its_scope() {
    let mut e = mysql();
    run(
        &mut e,
        "SET SESSION NET_READ_TIMEOUT= 86400, SESSION NET_WRITE_TIMEOUT= 86300",
    );
    let sql = "SELECT @@net_read_timeout, @@net_write_timeout";
    assert_eq!(rows(&mut e, sql), ["86400|86300"]);
    run(
        &mut e,
        "SET SESSION sql_mode = '', LOCAL net_read_timeout = 5, @@net_write_timeout = 6",
    );
    let sql = "SELECT @@sql_mode, @@net_read_timeout, @@net_write_timeout";
    assert_eq!(rows(&mut e, sql), ["|5|6"]);
    let mut pg = Engine::new();
    assert!(
        pg.execute("SET SESSION lock_timeout = 1, SESSION statement_timeout = 2")
            .is_err()
    );
}

#[test]
fn show_table_status_lists_the_tables_of_the_database() {
    let mut e = mysql();
    run(
        &mut e,
        "CREATE TABLE b (id int PRIMARY KEY) COMMENT = 'of b'",
    );
    run(&mut e, "CREATE TABLE ab (id int) COLLATE = latin1_bin");
    run(&mut e, "CREATE VIEW v AS SELECT 1 AS a");
    let spg_engine::QueryResult::Rows { columns, .. } =
        e.execute("SHOW TABLE STATUS").expect("SHOW TABLE STATUS")
    else {
        panic!("no rows");
    };
    let names: Vec<&str> = columns.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(
        names.join(" "),
        "Name Engine Version Row_format Rows Avg_row_length Data_length Max_data_length \
         Index_length Data_free Auto_increment Create_time Update_time Check_time Collation \
         Checksum Create_options Comment"
    );
    for (filter, want) in [
        ("", &["ab", "b", "v"][..]),
        ("LIKE 'b'", &["b"]),
        ("LIKE '%b'", &["ab", "b"]),
        ("LIKE 'q'", &[]),
        ("WHERE engine IS NULL", &["v"]),
        ("WHERE Comment = 'of b'", &["b"]),
        ("WHERE Collation = 'latin1_bin'", &["ab"]),
    ] {
        let listed = rows(&mut e, &format!("SHOW TABLE STATUS {filter}"));
        let listed: Vec<&str> = listed.iter().filter_map(|r| r.split('|').next()).collect();
        assert_eq!(listed, want, "{filter}");
    }
    assert!(Engine::new().execute("SHOW TABLE STATUS").is_err());
}
