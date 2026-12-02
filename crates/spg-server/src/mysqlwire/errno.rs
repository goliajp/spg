//! MySQL sentences the engine words exactly as MySQL 9.7.2 does, each of
//! which belongs to one errno. Matched on the words, not the SQLSTATE:
//! PostgreSQL's one 22003 is two MySQL errnos (1264, 1690), and its 42704
//! covers types and operator classes MySQL would not number as a key.

/// Leading words, errno, SQLSTATE; all measured on 9.7.2.
const SENTENCES: &[(&str, u16, &str)] = &[
    // the strict-mode refusals of a value that does not fit its column
    ("Out of range value for column", 1264, "22003"),
    ("Data too long for column", 1406, "22001"),
    ("Incorrect integer value:", 1366, "HY000"),
    ("Incorrect string value:", 1366, "HY000"),
    ("Incorrect decimal value:", 1366, "HY000"),
    ("Incorrect DOUBLE value:", 1366, "HY000"),
    ("Incorrect FLOAT value:", 1366, "HY000"),
    ("Character set '", 3995, "HY000"),
    ("Data truncated for column", 1265, "01000"),
    ("Incorrect time value:", 1292, "22007"),
    ("Invalid default value for", 1067, "42000"),
    ("Incorrect date value:", 1292, "22007"),
    ("Incorrect datetime value:", 1292, "22007"),
    ("Unknown character set: ", 1115, "42000"),
    // RENAME INDEX of a key the table lacks, where DROP INDEX answers 1091
    ("Key '", 1176, "42000"),
    // an index key's column prefix, `s(5)`
    ("Key column '", 1072, "42000"),
    ("Key part '", 1391, "HY000"),
    ("Incorrect prefix key;", 1089, "HY000"),
    ("BLOB/TEXT column '", 1170, "42000"),
    ("You cannot use the alias '", 3594, "HY000"),
    // DROP PRIMARY KEY under an AUTO_INCREMENT column no other key covers
    (
        "Incorrect table definition; there can be only one auto column",
        1075,
        "42000",
    ),
];

pub(super) fn of_sentence(msg: &str) -> Option<(u16, &'static str)> {
    SENTENCES
        .iter()
        .find(|(lead, ..)| msg.starts_with(lead))
        .map(|&(_, errno, state)| (errno, state))
}

/// A statement the parser refuses: a syntax error, but for a character set
/// there is none of.
pub(super) fn of_parse_error(
    sql: &str,
    p: &spg_sql::parser::ParseError,
) -> (u16, &'static str, String) {
    if p.message.starts_with("Unknown character set: ") {
        return (1115, "42000", p.message.clone());
    }
    let text = super::mysql_syntax_error_text(sql, p.token_pos);
    (1064, "42000", text)
}
