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

#[test]
fn show_tables_reports_column_definitions_at_prepare_and_execution() {
    use crate::e2e_mysqlwire_query::{read_packet, send_query, write_packet};
    use crate::e2e_mysqlwire_stmt::send_prepare;

    let (_guard, addr) = spawn();
    let mut session = auth_open_mode_with_db(&addr, "spg");
    exec_ok(&mut session, "CREATE DATABASE `été`");
    for (sql, name, full, dictionary) in [
        ("SHOW TABLES", "Tables_in_spg", false, false),
        (
            "SHOW FULL TABLES FROM `été` LIKE 'é%'",
            "Tables_in_été (é%)",
            true,
            false,
        ),
        (
            "SHOW FULL TABLES FROM `été` WHERE Table_type = 'VIEW'",
            "Tables_in_été",
            true,
            true,
        ),
    ] {
        let count = 1 + u8::from(full);
        let verify = |session: &mut _, dictionary| {
            assert_eq!(read_packet(session).1, show_column(name, false, dictionary));
            if full {
                assert_eq!(
                    read_packet(session).1,
                    show_column("Table_type", true, dictionary)
                );
            }
            assert_eq!(read_packet(session).1[0], 0xfe);
        };
        send_query(&mut session, sql);
        assert_eq!(read_packet(&mut session).1, [count]);
        verify(&mut session, dictionary);
        assert_eq!(read_packet(&mut session).1[0], 0xfe);

        send_prepare(&mut session, sql);
        let prepared = read_packet(&mut session).1;
        assert_eq!(&prepared[5..9], &[count, 0, 0, 0]);
        verify(&mut session, true);
        let mut execute = vec![0x17];
        execute.extend_from_slice(&prepared[1..5]);
        execute.extend_from_slice(&[0, 1, 0, 0, 0]);
        write_packet(&mut session, 0, &execute);
        assert_eq!(read_packet(&mut session).1, [count]);
        verify(&mut session, dictionary);
        assert_eq!(read_packet(&mut session).1[0], 0xfe);
    }
}

fn show_column(name: &str, table_type: bool, dictionary: bool) -> Vec<u8> {
    let (schema, table) = if dictionary {
        ("information_schema", "tbl")
    } else {
        ("", "tables")
    };
    let mut packet = Vec::new();
    for field in ["def", schema, "TABLES", table, name, name] {
        packet.push(u8::try_from(field.len()).unwrap());
        packet.extend_from_slice(field.as_bytes());
    }
    let (length, ty, flags): (u32, u8, u16) = match (table_type, dictionary) {
        (false, false) => (256, 0xfd, 0x1081),
        (false, true) => (256, 0xfd, 0x5081),
        (true, false) => (44, 0xfe, 0x1181),
        (true, true) => (44, 0xfe, 0x5189),
    };
    packet.extend_from_slice(&[12, 45, 0]);
    packet.extend_from_slice(&length.to_le_bytes());
    packet.push(ty);
    packet.extend_from_slice(&flags.to_le_bytes());
    packet.extend_from_slice(&[0, 0, 0]);
    packet
}
