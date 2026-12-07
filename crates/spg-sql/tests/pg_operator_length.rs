use spg_sql::lexer::{Dialect, LexError, LexErrorKind, Token, tokenize_with};

#[test]
fn overlong_postgresql_operator_reports_only_the_operator() {
    let operator = "#".repeat(64);
    let prefix = "SELECT 'é', 1 ";
    for suffix in ["/* comment */ 2", "-- comment\n2"] {
        let sql = format!("{prefix}{operator}{suffix}");
        assert_eq!(
            tokenize_with(&sql, Dialect::PG).unwrap_err(),
            LexError {
                kind: LexErrorKind::OperatorTooLong(operator.clone()),
                pos: prefix.len(),
            },
        );
    }
}

#[test]
fn postgresql_operator_length_respects_comment_and_sign_boundaries() {
    let hashes = "#".repeat(63);
    for suffix in ["/* comment */2", "-- comment\n2"] {
        let sql = format!("1 {hashes}{suffix}");
        assert_eq!(
            tokenize_with(&sql, Dialect::PG).unwrap(),
            [
                Token::Integer(1),
                Token::Op(hashes.clone()),
                Token::Integer(2),
                Token::Eof
            ],
        );
    }
    let equals = "=".repeat(63);
    assert_eq!(
        tokenize_with(&format!("1 {equals}-2"), Dialect::PG).unwrap(),
        [
            Token::Integer(1),
            Token::Op(equals),
            Token::Minus,
            Token::Integer(2),
            Token::Eof
        ],
    );
}

#[test]
fn older_release_replay_keeps_the_original_operator_token() {
    let operator = "#".repeat(64);
    let replay = Dialect {
        older_release: true,
        ..Dialect::PG
    };
    assert_eq!(
        tokenize_with(&format!("1 {operator} 2"), replay).unwrap(),
        [
            Token::Integer(1),
            Token::Op(operator),
            Token::Integer(2),
            Token::Eof
        ],
    );
}

#[test]
fn mysql_still_treats_hashes_as_a_comment() {
    let comment = "#".repeat(64);
    let mysql = Dialect {
        speaks_mysql: true,
        ..Dialect::PG
    };
    assert_eq!(
        tokenize_with(&format!("1{comment} ignored\n+2"), mysql).unwrap(),
        [
            Token::Integer(1),
            Token::Plus,
            Token::Integer(2),
            Token::Eof
        ],
    );
}
