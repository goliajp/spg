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
