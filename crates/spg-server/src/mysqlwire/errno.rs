//! MySQL sentences the engine words exactly as MySQL 9.7.2 does, each of
//! which belongs to one errno. Matched on the words, not the SQLSTATE:
//! PostgreSQL's one 22003 is two MySQL errnos (1264, 1690), and its 42704
//! covers types and operator classes MySQL would not number as a key.

/// What a MySQL session's text is parsed in: a token index maps elsewhere
/// in another dialect.
pub(super) const MYSQL: spg_sql::lexer::Dialect = spg_sql::lexer::Dialect {
    backslash_escapes: true,
    double_quoted_identifiers: false,
    speaks_mysql: true,
    older_release: false,
};

/// A statement stopped by `KILL QUERY`, in MySQL's number and words.
pub(super) fn interrupted() -> (u16, &'static str, String) {
    (1317, "70100", "Query execution was interrupted".to_string())
}

/// Whether the error is the one a loop without the statement's token, such
/// as grouping or a routine's body, stops with when it finds it cancelled.
pub(super) fn is_killed(pg_state: &str, msg: &str) -> bool {
    pg_state == "57014" && msg == "canceling statement due to user request"
}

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
    ("Too-big precision ", 1426, "42000"),
    (
        "This command is not supported in the prepared statement protocol yet",
        1295,
        "HY000",
    ),
    ("Incorrect date value:", 1292, "22007"),
    ("Incorrect datetime value:", 1292, "22007"),
    ("Incorrect DATE value:", 1525, "HY000"),
    ("Incorrect DATETIME value:", 1525, "HY000"),
    ("Unknown character set: ", 1115, "42000"),
    ("Cannot create a JSON value from a string ", 3144, "22032"),
    ("Incorrect type for argument ", 3064, "HY000"),
    // a row where one value is wanted
    ("Operand should contain 1 column(s)", 1241, "21000"),
    // an integer variable given a string, decimal, ON or NULL (measured on 9.7.4)
    ("Incorrect argument type to variable '", 1232, "42000"),
    ("COLLATION '", 1253, "42000"),
    ("Can't create database '", 1007, "HY000"),
    ("Can't drop database '", 1008, "HY000"),
    ("Database '", 3503, "42Y07"),
    ("No database selected", 1046, "3D000"),
    // USE of a database the account holds no privilege in
    ("Access denied for user '", 1044, "42000"),
    ("Invalid use of NULL value", 1138, "22004"),
    ("All parts of a PRIMARY KEY must be NOT NULL", 1171, "42000"),
    ("The value specified for generated column '", 3105, "HY000"),
    ("Unknown table '", 1051, "42S02"),
    ("Not unique table/alias: '", 1066, "42000"),
    (
        "'Changing the STORED status' is not supported",
        3106,
        "HY000",
    ),
    ("Referencing column '", 3780, "HY000"),
    // a follower's write, worded as MySQL 9.7.4 with super_read_only words it
    ("The MySQL server is running with the ", 1290, "HY000"),
    ("Check constraint '", 3818, "HY000"),
    ("Column '", 3108, "HY000"),
    ("Expression of generated column '", 3763, "HY000"),
    ("Expression of functional index '", 3758, "HY000"),
    ("Can't DROP '", 1091, "42000"),
    ("Unknown column '", 1054, "42S22"),
    ("Incorrect usage of DEFAULT and", 1221, "HY000"),
    ("Generated column can refer only to", 3107, "HY000"),
    ("Generated column '", 3109, "HY000"),
    ("Default value expression of column '", 3772, "HY000"),
    (
        "A table must have at least one visible column.",
        4028,
        "HY000",
    ),
    // RENAME INDEX of a key the table lacks, where DROP INDEX answers 1091
    ("Key '", 1176, "42000"),
    // an index key's column prefix, `s(5)`
    ("Key column '", 1072, "42000"),
    ("Key part '", 1391, "HY000"),
    ("Incorrect prefix key;", 1089, "HY000"),
    ("BLOB/TEXT column '", 1170, "42000"),
    ("In definition of view, derived table", 1353, "HY000"),
    ("You cannot use the alias '", 3594, "HY000"),
    (
        "Incorrect parameters in the call to native function '",
        1583,
        "42000",
    ),
    (
        "Index out of bounds in regular expression search.",
        3686,
        "HY000",
    ),
    ("Illegal argument to a regular expression.", 3685, "HY000"),
    (
        "Internal error in the regular expression library.",
        3687,
        "HY000",
    ),
    ("Syntax error in regular expression on line ", 3688, "HY000"),
    (
        "Mismatched parenthesis in regular expression.",
        3691,
        "HY000",
    ),
    (
        "The maximum is less than the minumum in a {min,max} interval.",
        3693,
        "HY000",
    ),
    (
        "The regular expression contains an unclosed bracket expression.",
        3696,
        "HY000",
    ),
    (
        "The regular expression contains an [x-y] character range where x comes after y.",
        3697,
        "HY000",
    ),
    (
        "Unrecognized escape sequence in regular expression.",
        3689,
        "HY000",
    ),
    ("A capture group has an invalid name.", 3887, "HY000"),
    (
        "Invalid match mode flag in regular expression.",
        3900,
        "HY000",
    ),
    // a trigger's name and body, measured on 9.7.4
    ("Trigger already exists", 1359, "HY000"),
    (
        "Access denied; you need (at least one of) the ",
        1227,
        "42000",
    ),
    ("Trigger does not exist", 1360, "HY000"),
    ("The user specified as a definer (", 1449, "HY000"),
    ("Updating of ", 1362, "HY000"),
    ("Unknown system variable ", 1193, "HY000"),
    ("There is no NEW row in on ", 1363, "HY000"),
    ("There is no OLD row in on ", 1363, "HY000"),
    // DROP PRIMARY KEY under an AUTO_INCREMENT column no other key covers
    (
        "Incorrect table definition; there can be only one auto column",
        1075,
        "42000",
    ),
];

pub(super) fn of_sentence(msg: &str) -> Option<(u16, &'static str)> {
    // `SELECT command denied to user 'a'@'h' for table 't'`
    if msg.contains(" command denied to user '") {
        let column = msg.contains(" for column '");
        return Some((if column { 1143 } else { 1142 }, "42000"));
    }
    if msg.starts_with("Expression #") && msg.ends_with("this is incompatible with DISTINCT") {
        return Some((3065, "HY000"));
    }
    if msg.starts_with("Column '") && msg.ends_with("' in order clause is ambiguous") {
        return Some((1052, "23000"));
    }
    if msg.ends_with(", hence column cannot be dropped or renamed.") {
        return Some((3959, "HY000"));
    }
    if msg.starts_with("View '") && msg.contains("' references invalid table(s) or column(s)") {
        return Some((1356, "HY000"));
    }
    if msg.starts_with("Unknown table '") && msg.ends_with("' in information_schema") {
        return Some((1109, "42S02"));
    }
    if msg.starts_with('\'')
        && (msg.ends_with("' is not VIEW") || msg.ends_with("' is not BASE TABLE"))
    {
        return Some((1347, "HY000"));
    }
    if msg.starts_with("An expression of a check constraint '") {
        let errno = if msg.contains("' cannot refer to ") {
            3816
        } else if msg.ends_with("disallowed function.") {
            3815
        } else {
            3814
        };
        return Some((errno, "HY000"));
    }
    if msg.starts_with("Expression of generated column '") && msg.ends_with("function.") {
        return Some((3102, "HY000"));
    }
    SENTENCES
        .iter()
        .find(|(lead, ..)| msg.starts_with(lead))
        .map(|&(_, errno, state)| (errno, state))
}

/// The ERR packet for an engine error outside a statement (COM_INIT_DB of
/// `arg`), worded and numbered as a statement's would be.
pub(super) fn err_packet(e: &spg_engine::EngineError, arg: &str) -> Vec<u8> {
    let (errno, state, msg) = super::mysql_error_parts(e, "", arg);
    super::encode_err_packet(errno, state, &msg)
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
    if p.message == spg_sql::parser::mysql_row_operand::ROW_OPERAND {
        return (1241, "21000", p.message.clone());
    }
    if p.message == "No tables used" {
        return (1096, "HY000", p.message.clone());
    }
    if p.message.starts_with("All parts of a PRIMARY KEY") {
        return (1171, "42000", p.message.clone());
    }
    if p.message.starts_with("Conflicting declarations: ") {
        return (1302, "HY000", p.message.clone());
    }
    // MySQL has no WITH query that changes rows: its grammar stops at the verb
    let nested = (p.message == spg_sql::element_position::NESTED_WRITE)
        .then(|| spg_sql::element_position::modifying_with_verb(sql, MYSQL))
        .flatten();
    let text = super::mysql_syntax_error_text(sql, nested.unwrap_or(p.token_pos));
    (1064, "42000", text)
}

/// A key of a table definition the engine refused in PostgreSQL's words,
/// or a subquery of more than one column where one value is wanted.
pub(super) fn of_key_fault(msg: &str) -> Option<(u16, &'static str, String)> {
    if msg == "subquery must return only one column" {
        let operand = spg_sql::parser::mysql_row_operand::ROW_OPERAND;
        return Some((1241, "21000", operand.into()));
    }
    if msg.starts_with("multiple primary keys for table \"") {
        return Some((1068, "42000", String::from("Multiple primary key defined")));
    }
    let name = (msg.strip_prefix("column \""))?.strip_suffix("\" named in key does not exist")?;
    let message = format!("Key column '{name}' doesn't exist in table");
    Some((1072, "42000", message))
}

#[cfg(test)]
mod tests {
    use spg_engine::EngineError;
    use spg_engine::eval::EvalError;

    fn answered(message: &str) -> (u16, &'static str, String) {
        let raised = EngineError::Eval(EvalError::Raised {
            sqlstate: "57014".into(),
            message: message.into(),
        });
        super::super::mysql_error_parts(&raised, "d", "SELECT 1")
    }

    #[test]
    fn only_a_cancel_the_client_asked_for_is_an_interrupted_query() {
        let killed = answered("canceling statement due to user request");
        assert_eq!(killed, super::interrupted());
        assert_eq!(killed.0, 1317);
        let timed_out = answered("canceling statement due to statement timeout");
        assert_ne!(timed_out.0, 1317, "{timed_out:?}");
    }
}
