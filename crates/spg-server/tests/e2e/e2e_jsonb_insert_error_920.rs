use crate::common::ChildGuard;
use crate::e2e_error_position_900::{field, open, query};
use crate::e2e_table_locks_920::{spawn, unique_dir};

#[test]
fn jsonb_insert_reports_the_postgresql_duplicate_key_diagnostic() {
    let dir = unique_dir();
    let (child, addr) = spawn(&dir);
    let _child = ChildGuard(child);
    let mut stream = open(&addr);
    for sql in [
        r#"SELECT jsonb_insert('{"a":1}','{a}','2')"#,
        r#"SELECT jsonb_insert('[{"a":1}]','{0,a}','2',true)"#,
    ] {
        let messages = query(&mut stream, sql);
        let error = messages.iter().find(|m| m.ty == b'E').expect(sql);
        assert_eq!(
            (*b"CMH").map(|code| field(&error.body, code).unwrap_or_default()),
            [
                "22023",
                "cannot replace existing key",
                "Try using the function jsonb_set to replace key value.",
            ]
            .map(String::from),
            "{sql}"
        );
    }
}
