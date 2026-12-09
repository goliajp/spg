//! A rule's UPDATE or DELETE naming NEW or OLD written as one statement
//! over all the rows it is run for, as PostgreSQL's rewrite of the rule is.

use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::ColumnSchema;

use super::Images;

/// `text`, an UPDATE or DELETE naming NEW or OLD, as one statement over
/// every row in `hits`: each image a `(VALUES …)` list of its rows, numbered
/// by place and joined to the other image by that number, so a row the
/// command reaches is changed once, by the first row that reaches it, as
/// PostgreSQL's rewrite of the rule changes it. `None` where the command
/// has a RETURNING or a value has no literal.
///
/// `text` is the command as a rule keeps it, its statement's rendering:
/// every binary operator in parentheses, so `IS DISTINCT FROM` puts no FROM
/// at the top level; a join in one pair of parentheses only where it needs
/// them, so none starts another; and a DELETE's USING list folded into an
/// EXISTS, so a DELETE has no sources here and its images come in a USING
/// list of their own.
pub(super) fn joined(
    text: &str,
    update: bool,
    hits: &[&Images],
    columns: &[ColumnSchema],
) -> Option<String> {
    let text = &image_columns(text)?;
    let (tokens, offsets) =
        spg_sql::lexer::tokenize_with_offsets(text, spg_sql::lexer::Dialect::PG).ok()?;
    let Shape {
        sources,
        cond,
        lateral,
        subqueries,
    } = shape(&tokens, update)?;
    let sources = sources.map(|i| offsets[i]);
    let subqueries = subqueries.into_iter().map(|i| offsets[i]);
    let names: Vec<String> = (columns.iter()).map(|c| image_column(&c.name)).collect();
    let mut images = Vec::new();
    for (name, old) in [("new", false), ("old", true)] {
        let mut lists = Vec::new();
        for (k, (new_row, old_row)) in hits.iter().enumerate() {
            let Some(row) = (if old { old_row } else { new_row }) else {
                continue;
            };
            let mut cells = alloc::vec![alloc::format!("{}", k + 1)];
            for (pos, v) in row.values.iter().enumerate() {
                let ty = columns.get(pos).map(|c| c.ty);
                let lit = crate::substitute::value_to_literal_expr_typed(v.clone(), ty).ok()?;
                cells.push(alloc::format!("{lit}"));
            }
            lists.push(alloc::format!("({})", cells.join(", ")));
        }
        if !lists.is_empty() {
            let cols = names.join(", ");
            images.push(alloc::format!(
                "(VALUES {}) AS {name}(spg_rule_row, {cols})",
                lists.join(", ")
            ));
        }
    }
    let cut = cond.map_or(text.len(), |w| offsets[w]);
    let link = (images.len() == 2).then_some("new.spg_rule_row = old.spg_rule_row");
    let images = images.join(", ");
    let mut sql = match (sources, update) {
        // the images first, for a source naming NEW or OLD to read them
        (Some(at), _) if lateral => {
            let mut sql = alloc::format!("{} {images}, ", &text[..at]);
            let mut from = at;
            for sub in subqueries {
                sql.push_str(&text[from..sub]);
                sql.push_str("LATERAL ");
                from = sub;
            }
            sql.push_str(text[from..cut].trim_end());
            sql
        }
        (Some(_), _) => alloc::format!("{}, {images}", text[..cut].trim_end()),
        (None, true) => alloc::format!("{} FROM {images}", text[..cut].trim_end()),
        (None, false) => alloc::format!("{} USING {images}", text[..cut].trim_end()),
    };
    match (cond.map(|w| text[offsets[w + 1]..].trim()), link) {
        (Some(c), Some(l)) => sql.push_str(&alloc::format!(" WHERE {l} AND ({c})")),
        (Some(c), None) => sql.push_str(&alloc::format!(" WHERE {c}")),
        (None, Some(l)) => sql.push_str(&alloc::format!(" WHERE {l}")),
        (None, None) => {}
    }
    Some(sql)
}

/// Where a rule command's parts are, as token indices.
struct Shape {
    /// the first token of an UPDATE's FROM list
    sources: Option<usize>,
    /// the WHERE keyword
    cond: Option<usize>,
    /// whether the sources name NEW or OLD: a subquery among them reaches
    /// the images only as a LATERAL one after them
    lateral: bool,
    /// the `(` of each subquery that is a source item
    subqueries: Vec<usize>,
}

/// The [`Shape`] of `tokens`; `None` where the command has a RETURNING.
fn shape(tokens: &[spg_sql::lexer::Token], update: bool) -> Option<Shape> {
    use spg_sql::lexer::Token;
    let (mut depth, mut sources, mut cond) = (0i32, None, None);
    for (i, t) in tokens.iter().enumerate() {
        match t {
            Token::LParen | Token::LBracket => depth += 1,
            Token::RParen | Token::RBracket => depth -= 1,
            _ if depth != 0 => {}
            Token::Ident(w) if w == "returning" => return None,
            Token::Where if cond.is_none() => cond = Some(i),
            // only the first: `ROWS FROM (…)` in the list holds another
            _ if sources.is_some() || cond.is_some() => {}
            Token::From if update => sources = Some(i + 1),
            _ => {}
        }
    }
    let mut subqueries = Vec::new();
    let mut lateral = false;
    if let Some(start) = sources {
        let end = cond.unwrap_or(tokens.len() - 1);
        source_items(tokens, start, end, &mut subqueries);
        lateral = (start..end).any(|i| {
            matches!(&tokens[i], Token::Ident(q) if q == "new" || q == "old")
                && tokens.get(i + 1) == Some(&Token::Dot)
        });
    }
    Some(Shape {
        sources,
        cond,
        lateral,
        subqueries,
    })
}

/// Push the `(` of each subquery among the source items in
/// `tokens[start..end]`: an item starts there, after a comma and after a
/// JOIN, and a parenthesized join holds items of its own.
fn source_items(tokens: &[spg_sql::lexer::Token], start: usize, end: usize, out: &mut Vec<usize>) {
    use spg_sql::lexer::Token;
    let (mut i, mut item) = (start, true);
    while i < end {
        match &tokens[i] {
            Token::LParen | Token::LBracket => {
                let close = closing(tokens, i);
                if item && tokens[i] == Token::LParen {
                    if joins_inside(tokens, i + 1, close) {
                        source_items(tokens, i + 1, close, out);
                    } else {
                        out.push(i);
                    }
                }
                (i, item) = (close + 1, false);
            }
            t => {
                item = matches!(t, Token::Comma | Token::Join);
                i += 1;
            }
        }
    }
}

/// The index of the token closing the parenthesis or bracket at `open`.
fn closing(tokens: &[spg_sql::lexer::Token], open: usize) -> usize {
    use spg_sql::lexer::Token;
    let mut depth = 0i32;
    for (i, t) in tokens.iter().enumerate().skip(open) {
        match t {
            Token::LParen | Token::LBracket => depth += 1,
            Token::RParen | Token::RBracket => {
                depth -= 1;
                if depth == 0 {
                    return i;
                }
            }
            _ => {}
        }
    }
    tokens.len() - 1
}

/// Whether `tokens[start..end]` is a join: a JOIN outside its parentheses.
fn joins_inside(tokens: &[spg_sql::lexer::Token], start: usize, end: usize) -> bool {
    use spg_sql::lexer::Token;
    let mut depth = 0i32;
    tokens[start..end].iter().any(|t| {
        match t {
            Token::LParen | Token::LBracket => depth += 1,
            Token::RParen | Token::RBracket => depth -= 1,
            _ => {}
        }
        depth == 0 && *t == Token::Join
    })
}

/// The name an image's column `name` has in its `(VALUES …)` list: one the
/// command's own columns cannot take, since an unqualified name never
/// reaches NEW or OLD.
fn image_column(name: &str) -> String {
    alloc::format!("\"spg_c_{}\"", name.replace('"', "\"\""))
}

/// `text` with each `new.c` and `old.c` naming its image's column.
fn image_columns(text: &str) -> Option<String> {
    use spg_sql::lexer::Token;
    let (tokens, offsets) =
        spg_sql::lexer::tokenize_with_offsets(text, spg_sql::lexer::Dialect::PG).ok()?;
    let mut out = String::new();
    let mut from = 0;
    for (i, w) in tokens.windows(3).enumerate() {
        let column = match w {
            [
                Token::Ident(q),
                Token::Dot,
                Token::Ident(c) | Token::QuotedIdent(c),
            ] if q == "new" || q == "old" => c,
            _ => continue,
        };
        let (start, end) = (offsets[i + 2], offsets[i + 3]);
        out.push_str(&text[from..start]);
        out.push_str(&image_column(column));
        // the space after the name stays
        let name = &text[start..end];
        out.push_str(&name[name.trim_end().len()..]);
        from = end;
    }
    out.push_str(&text[from..]);
    Some(out)
}
