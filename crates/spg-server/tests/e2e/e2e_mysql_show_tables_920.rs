use crate::e2e_mysqlwire_column_meta_920::defs;
use crate::e2e_mysqlwire_query::{auth_open_mode_with_db, exec_ok, query_rows, spawn};

fn assert_listing<const N: usize>(
    session: &mut std::net::TcpStream,
    sql: &str,
    labels: [&str; N],
    rows: &[[&str; N]],
) {
    let actual_labels: Vec<_> = defs(session, sql).into_iter().map(|def| def.0).collect();
    assert_eq!(actual_labels, labels, "{sql}");
    let expected: Vec<_> = rows
        .iter()
        .map(|row| row.map(|value| Some(value.to_string())))
        .collect();
    assert_eq!(query_rows(session, sql), expected, "{sql}");
}

#[test]
fn show_tables_uses_the_selected_database_name_and_sorts_visible_relations() {
    let (_guard, addr) = spawn();
    let mut session = auth_open_mode_with_db(&addr, "spg");
    for sql in [
        "CREATE DATABASE `RoundÉ`",
        "CREATE DATABASE r41_other",
        "USE `RoundÉ`",
        "CREATE TABLE zed(i INT)",
        "CREATE TABLE `éclair`(i INT)",
        "CREATE TABLE alpha(i INT)",
        "CREATE TABLE `Alpha`(i INT)",
        "CREATE TABLE `Zed`(i INT)",
        "CREATE VIEW middle AS SELECT i FROM alpha",
        "CREATE TEMPORARY TABLE tmp(i INT)",
        "CREATE TABLE r41_other.other_table(i INT)",
    ] {
        exec_ok(&mut session, sql);
    }
    assert_listing(
        &mut session,
        "SHOW TABLES",
        ["Tables_in_RoundÉ"],
        &[
            ["Alpha"],
            ["Zed"],
            ["alpha"],
            ["middle"],
            ["zed"],
            ["éclair"],
        ],
    );
    assert_listing(
        &mut session,
        "SHOW FULL TABLES",
        ["Tables_in_RoundÉ", "Table_type"],
        &[
            ["Alpha", "BASE TABLE"],
            ["Zed", "BASE TABLE"],
            ["alpha", "BASE TABLE"],
            ["middle", "VIEW"],
            ["zed", "BASE TABLE"],
            ["éclair", "BASE TABLE"],
        ],
    );
    assert_listing(
        &mut session,
        "SHOW TABLES LIKE 'a%'",
        ["Tables_in_RoundÉ (a%)"],
        &[["alpha"]],
    );
    assert_listing(
        &mut session,
        "SHOW TABLES LIKE 'É%'",
        ["Tables_in_RoundÉ (É%)"],
        &[],
    );
    assert_listing(
        &mut session,
        "SHOW FULL TABLES WHERE Table_type = 'VIEW'",
        ["Tables_in_RoundÉ", "Table_type"],
        &[["middle", "VIEW"]],
    );
    assert_listing(
        &mut session,
        "SHOW TABLES WHERE `Tables_in_RoundÉ` = 'Alpha'",
        ["Tables_in_RoundÉ"],
        &[["Alpha"]],
    );
    assert_listing(
        &mut session,
        "SHOW FULL TABLES FROM r41_other",
        ["Tables_in_r41_other", "Table_type"],
        &[["other_table", "BASE TABLE"]],
    );
    assert_listing(
        &mut session,
        "SHOW TABLES IN r41_other LIKE 'other%'",
        ["Tables_in_r41_other (other%)"],
        &[["other_table"]],
    );
}
