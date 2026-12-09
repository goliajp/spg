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
pub(super) fn joined(
    text: &str,
    update: bool,
    hits: &[&Images],
    columns: &[ColumnSchema],
) -> Option<String> {
    use spg_sql::lexer::Token;
    let lateral = image_in_sources(text, update)?;
    let text = &image_columns(text)?;
    let (tokens, offsets) =
        spg_sql::lexer::tokenize_with_offsets(text, spg_sql::lexer::Dialect::PG).ok()?;
    let (mut depth, mut cond, mut sources) = (0i32, None, None);
    // where a subquery among the sources starts: it reads the images laterally
    let mut subqueries = Vec::new();
    for (i, t) in tokens.iter().enumerate() {
        match t {
            Token::LParen
                if depth == 0
                    && sources.is_some()
                    && cond.is_none()
                    && matches!(tokens.get(i + 1), Some(Token::Select | Token::Values))
                    && starts_item(&tokens[i - 1]) =>
            {
                subqueries.push(offsets[i]);
                depth += 1;
            }
            Token::LParen => depth += 1,
            Token::RParen => depth -= 1,
            _ if depth != 0 => {}
            Token::Ident(w) if w == "returning" => return None,
            Token::Where if cond.is_none() => cond = Some(i),
            Token::From if update && cond.is_none() => sources = Some(offsets[i + 1]),
            Token::Ident(w) if !update && w == "using" && cond.is_none() => {
                sources = Some(offsets[i + 1]);
            }
            _ => {}
        }
    }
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

/// Whether a FROM or USING item of `text` names NEW or OLD inside it: a
/// subquery there reaches the images only as a LATERAL one after them.
fn image_in_sources(text: &str, update: bool) -> Option<bool> {
    use spg_sql::lexer::Token;
    let (tokens, _) =
        spg_sql::lexer::tokenize_with_offsets(text, spg_sql::lexer::Dialect::PG).ok()?;
    let (mut depth, mut sources) = (0i32, false);
    for (i, t) in tokens.iter().enumerate() {
        match t {
            Token::LParen => depth += 1,
            Token::RParen => depth -= 1,
            Token::From if depth == 0 && update => sources = true,
            Token::Ident(w) if depth == 0 && !update && w == "using" => sources = true,
            Token::Where if depth == 0 => sources = false,
            Token::Ident(q) if sources && (q == "new" || q == "old") => {
                if matches!(tokens.get(i + 1), Some(Token::Dot)) {
                    return Some(true);
                }
            }
            _ => {}
        }
    }
    Some(false)
}

/// Whether a source item starts after `t`.
fn starts_item(t: &spg_sql::lexer::Token) -> bool {
    use spg_sql::lexer::Token;
    match t {
        Token::Comma | Token::From => true,
        Token::Ident(w) => w == "join" || w == "using",
        _ => false,
    }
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
