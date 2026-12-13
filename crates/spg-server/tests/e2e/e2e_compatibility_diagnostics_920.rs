use crate::common::ChildGuard;
use crate::e2e_drop_column_920::start;
use crate::e2e_error_position_900::{field, query};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn match_full_reports_the_constraint_and_mixed_null_detail() {
    let (child, mut client) = start(&unique_dir());
    let _child = ChildGuard(child);
    for sql in [
        "CREATE SCHEMA diagnostic",
        "CREATE TABLE diagnostic.p (a int, b int, PRIMARY KEY (a,b))",
        "INSERT INTO diagnostic.p VALUES (1,2)",
        "CREATE TABLE diagnostic.c (a int, b int, CONSTRAINT match_both FOREIGN KEY (a,b) \
         REFERENCES diagnostic.p (a,b) MATCH FULL)",
        "INSERT INTO diagnostic.c VALUES (1,2), (NULL,NULL)",
    ] {
        ok(&mut client, sql);
    }

    for sql in [
        "INSERT INTO diagnostic.c VALUES (1,NULL)",
        "UPDATE diagnostic.c SET a = NULL WHERE b = 2",
    ] {
        let messages = query(&mut client, sql);
        let error = messages.iter().find(|message| message.ty == b'E').unwrap();
        for (code, expected) in [
            (b'C', "23503"),
            (
                b'M',
                "insert or update on table \"c\" violates foreign key constraint \"match_both\"",
            ),
            (
                b'D',
                "MATCH FULL does not allow mixing of null and nonnull key values.",
            ),
            (b's', "diagnostic"),
            (b't', "c"),
            (b'n', "match_both"),
        ] {
            assert_eq!(field(&error.body, code).as_deref(), Some(expected), "{sql}");
        }
    }
    assert_eq!(ok(&mut client, "SELECT count(*) FROM diagnostic.c"), ["2"]);
}

#[test]
fn disabled_prepare_transaction_reports_a_hint_and_ends_the_block() {
    let (child, mut client) = start(&unique_dir());
    let _child = ChildGuard(child);
    ok(&mut client, "CREATE TABLE prepared_work (id integer)");
    ok(&mut client, "BEGIN");
    ok(&mut client, "INSERT INTO prepared_work VALUES (1)");
    let messages = query(&mut client, "PREPARE TRANSACTION 'disabled'");
    let error = messages.iter().find(|message| message.ty == b'E').unwrap();
    for (code, expected) in [
        (b'C', "55000"),
        (b'M', "prepared transactions are disabled"),
        (
            b'H',
            "Set \"max_prepared_transactions\" to a nonzero value.",
        ),
    ] {
        assert_eq!(field(&error.body, code).as_deref(), Some(expected));
    }
    for sql in ["ROLLBACK", "PREPARE TRANSACTION 'outside'"] {
        let messages = query(&mut client, sql);
        assert!(messages.iter().all(|message| message.ty != b'E'), "{sql}");
        let tag = messages.iter().find(|message| message.ty == b'C').unwrap();
        assert_eq!(tag.body, b"ROLLBACK\0", "{sql}");
        let notice = messages.iter().find(|message| message.ty == b'N').unwrap();
        assert_eq!(field(&notice.body, b'C').as_deref(), Some("25P01"));
        assert_eq!(
            field(&notice.body, b'M').as_deref(),
            Some("there is no transaction in progress")
        );
    }
    assert_eq!(ok(&mut client, "SELECT count(*) FROM prepared_work"), ["0"]);
    ok(&mut client, "BEGIN");
    let messages = query(&mut client, "SELECT 1 / 0");
    assert!(messages.iter().any(|message| message.ty == b'E'));
    let messages = query(&mut client, "PREPARE TRANSACTION 'already_failed'");
    let error = messages.iter().find(|message| message.ty == b'E');
    assert_eq!(
        error.and_then(|message| field(&message.body, b'C')),
        None,
        "{:?}",
        error.and_then(|message| field(&message.body, b'M')),
    );
    let tag = messages.iter().find(|message| message.ty == b'C').unwrap();
    assert_eq!(tag.body, b"ROLLBACK\0");
}

#[test]
fn finishing_a_prepared_transaction_reports_a_missing_identifier() {
    let (child, mut client) = start(&unique_dir());
    let _child = ChildGuard(child);
    for command in ["COMMIT PREPARED", "ROLLBACK PREPARED"] {
        let sql = format!("{command} /* comment */ 'it''s missing'");
        let messages = query(&mut client, &sql);
        let error = messages.iter().find(|message| message.ty == b'E').unwrap();
        assert_eq!(field(&error.body, b'C').as_deref(), Some("42704"), "{sql}");
        assert_eq!(
            field(&error.body, b'M').as_deref(),
            Some("prepared transaction with identifier \"it's missing\" does not exist"),
            "{sql}"
        );

        ok(&mut client, "BEGIN");
        let messages = query(&mut client, &sql);
        let error = messages.iter().find(|message| message.ty == b'E').unwrap();
        let expected = format!("{command} cannot run inside a transaction block");
        assert_eq!(field(&error.body, b'C').as_deref(), Some("25001"), "{sql}");
        assert_eq!(
            field(&error.body, b'M').as_deref(),
            Some(expected.as_str()),
            "{sql}"
        );
        ok(&mut client, "ROLLBACK");
    }
}
