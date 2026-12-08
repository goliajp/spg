//! Where PostgreSQL 18.6 points for `could not identify column "f" in
//! record data type`: at the record expression in `(…).f`, past its
//! opening parentheses.

/// The 1-based character position, if `sql` selects `field` from a parenthesised expression.
pub(super) fn record_field_position(sql: &str, field: &str) -> Option<usize> {
    let chars: Vec<char> = sql.chars().collect();
    let name: Vec<char> = field.chars().collect();
    let selects = |at: usize| {
        let mut i = at + 1;
        while chars.get(i).is_some_and(|c| c.is_whitespace()) {
            i += 1;
        }
        chars.get(i) == Some(&'.')
            && chars
                .get(i + 1..i + 1 + name.len())
                .is_some_and(|w| w.iter().zip(&name).all(|(a, b)| a.eq_ignore_ascii_case(b)))
            && !chars
                .get(i + 1 + name.len())
                .is_some_and(|c| c.is_alphanumeric() || *c == '_')
    };
    let close = (0..chars.len()).find(|&i| chars[i] == ')' && selects(i))?;
    let mut depth = 0usize;
    let mut open = None;
    for i in (0..close).rev() {
        match chars[i] {
            ')' => depth += 1,
            '(' if depth == 0 => {
                open = Some(i);
                break;
            }
            '(' => depth -= 1,
            _ => {}
        }
    }
    let mut at = open? + 1;
    while chars
        .get(at)
        .is_some_and(|c| *c == '(' || c.is_whitespace())
    {
        at += 1;
    }
    Some(at + 1)
}

fn word_at(chars: &[char], at: usize, word: &[char]) -> bool {
    let boundary = |i: Option<&char>| !i.is_some_and(|c| c.is_alphanumeric() || *c == '_');
    chars
        .get(at..at + word.len())
        .is_some_and(|w| w.iter().zip(word).all(|(a, b)| a.eq_ignore_ascii_case(b)))
        && boundary(at.checked_sub(1).and_then(|i| chars.get(i)))
        && boundary(chars.get(at + word.len()))
}

/// Where `column.field` is written (`SET c.f = …`, an INSERT's `(c.f)`), at the column.
pub(super) fn field_target_position(sql: &str, column: &str, field: &str) -> Option<usize> {
    let chars: Vec<char> = sql.chars().collect();
    let (col, f): (Vec<char>, Vec<char>) = (column.chars().collect(), field.chars().collect());
    (0..chars.len())
        .find(|&i| {
            word_at(&chars, i, &col) && {
                let mut j = i + col.len();
                while chars.get(j).is_some_and(|c| c.is_whitespace()) {
                    j += 1;
                }
                // an element's field, `d[1].f`
                if chars.get(j) == Some(&'[') {
                    j += chars[j..]
                        .iter()
                        .position(|c| *c == ']')
                        .map_or(0, |k| k + 1);
                }
                chars.get(j) == Some(&'.') && word_at(&chars, j + 1, &f)
            }
        })
        .map(|i| i + 1)
}

/// The `nth` (1-based) entry naming `column` in an INSERT's column list.
pub(super) fn insert_column_position(sql: &str, column: &str, nth: usize) -> Option<usize> {
    let lower = sql.to_ascii_lowercase();
    if !spg_sql::tx_control::head_word(sql).eq_ignore_ascii_case("insert") {
        return None;
    }
    let chars: Vec<char> = sql.chars().collect();
    let open = chars.iter().position(|c| *c == '(')?;
    let close = (open..chars.len()).find(|&i| chars[i] == ')')?;
    let col: Vec<char> = column.chars().collect();
    // an entry is a name after `(` or `,`, not a field after a dot
    let entry = |i: usize| {
        let mut k = i;
        while k > open && chars[k - 1].is_whitespace() {
            k -= 1;
        }
        matches!(chars.get(k - 1), Some('(' | ','))
    };
    (open + 1..close)
        .filter(|&i| word_at(&chars, i, &col) && entry(i))
        .nth(nth - 1)
        .map(|i| i + 1)
}

/// The position of a field target's refusal, by its message: a field the column cannot take,
/// a column named twice in an INSERT's list, or one its table lacks.
pub(super) fn message_position(sql: &str, msg: &str) -> Option<usize> {
    // the first line: a HINT may follow
    let msg = msg.lines().next()?;
    // set operation branches of different widths: the first that differs
    if msg.starts_with("each ") && msg.ends_with(" query must have the same number of columns") {
        return spg_sql::element_position::set_operation_position(sql, spg_sql::lexer::Dialect::PG);
    }
    if let Some(f) = msg.strip_prefix("could not identify column \"") {
        return record_field_position(sql, f.split('"').next()?);
    }
    let quoted: Vec<&str> = msg.split('"').skip(1).step_by(2).collect();
    if msg.starts_with("cannot assign to field ")
        && let [field, column, ..] = quoted.as_slice()
    {
        return field_target_position(sql, column, field);
    }
    if msg.contains("\" appears twice in ") && msg.ends_with(" constraint") {
        return spg_sql::element_position::repeated_key_position(sql, spg_sql::lexer::Dialect::PG);
    }
    if msg.ends_with(" specified more than once") {
        return insert_column_position(sql, quoted.first()?, 2);
    }
    if msg.starts_with("column \"")
        && msg.contains("\" of relation \"")
        && msg.ends_with(" does not exist")
    {
        return insert_column_position(sql, quoted.first()?, 1)
            .or_else(|| set_target_position(sql, quoted.first()?));
    }
    None
}

/// The SET target named `column`, after the first SET.
fn set_target_position(sql: &str, column: &str) -> Option<usize> {
    let chars: Vec<char> = sql.chars().collect();
    let set: Vec<char> = "set".chars().collect();
    let from = (0..chars.len()).find(|&i| word_at(&chars, i, &set))? + set.len();
    let col: Vec<char> = column.chars().collect();
    (from..chars.len())
        .find(|&i| word_at(&chars, i, &col))
        .map(|i| i + 1)
}

/// A FROM item a query names but does not have is pointed at where it
/// qualifies something (`c.*`, `c.a`), not where the same word stands alone
/// (`(c).*` reads a column `c`).
pub(super) fn qualifier_position(sql: &str, name: &str, msg: &str) -> Option<usize> {
    if !msg.contains("FROM-clause entry for table") {
        return None;
    }
    let (tokens, offsets) =
        spg_sql::lexer::tokenize_with_offsets(sql, spg_sql::lexer::Dialect::PG).ok()?;
    let at = tokens.windows(2).position(|w| {
        matches!(&w[0], spg_sql::lexer::Token::Ident(s) | spg_sql::lexer::Token::QuotedIdent(s)
            if s.eq_ignore_ascii_case(name))
            && matches!(w[1], spg_sql::lexer::Token::Dot)
    })?;
    Some(sql[..offsets[at]].chars().count() + 1)
}

/// Whether token `at` is an attribute's type: `ADD ATTRIBUTE e mood`,
/// `ALTER ATTRIBUTE a TYPE mood`.
pub(super) fn attribute_type(tokens: &[spg_sql::lexer::Token], at: Option<usize>) -> bool {
    let word = |k: usize| matches!(tokens.get(k), Some(spg_sql::lexer::Token::Ident(w)) if w.eq_ignore_ascii_case("attribute"));
    at.is_some_and(|i| (i >= 2 && word(i - 2)) || (i >= 3 && word(i - 3)))
}

/// Whether token `at` comes right after the keyword `word` (`RETURNS t`).
pub(super) fn follows_word(
    tokens: &[spg_sql::lexer::Token],
    at: Option<usize>,
    word: &str,
) -> bool {
    at.is_some_and(|i| {
        i > 0 && matches!(&tokens[i - 1], spg_sql::lexer::Token::Ident(w) if w.eq_ignore_ascii_case(word))
    })
}
