//! Where a string literal and the type it is cast to sit in the text.

/// The 1-based position of the string literal cast to a reg* type
/// (`'…'::regoperator`) that reads `named`, else of the first.
pub(super) fn reg_cast_literal_position(sql: &str, named: &str) -> Option<usize> {
    reg_cast_literal_where(sql, &|s| s == named).or_else(|| reg_cast_literal_where(sql, &|_| true))
}

/// The 1-based position of the array literal (`'{a,zzz}'`) holding the
/// element `v`.
pub(super) fn array_literal_holding(sql: &str, v: &str) -> Option<usize> {
    let holds = |l: &str| {
        let inner = l.strip_prefix('{').and_then(|l| l.strip_suffix('}'));
        // an element, or a field of a record element (`'{"(x,y)"}'`)
        let part = |e: &str| e.trim().trim_matches('"').trim_matches(['(', ')']) == v;
        // a multirange's ranges are not elements
        let ranges = |i: &str| i.trim_start().starts_with(['[', '(']);
        inner.is_some_and(|i| !ranges(i) && i.split(',').any(part))
    };
    spg_sql::parser::string_literal_position_where(sql, spg_sql::lexer::Dialect::PG, holds)
}

/// The zone a `time zone "…" not recognized` refusal names.
pub(super) fn unrecognized_zone(msg: &str) -> Option<&str> {
    msg.strip_prefix("time zone \"")
        .and_then(|r| r.strip_suffix("\" not recognized"))
}

/// A zone a timestamp literal names, lowercased: under that literal (AT TIME
/// ZONE's keeps its case and has no caret).
pub(super) fn zone_literal(sql: &str, zone: &str) -> Option<usize> {
    let names = |lit: &str| {
        lit.trim_end()
            .rsplit_once(' ')
            .is_some_and(|(_, z)| z.to_ascii_lowercase() == zone)
    };
    spg_sql::parser::string_literal_position_where(sql, spg_sql::lexer::Dialect::PG, names)
}

/// The first range literal: one bound `v` when given, else any.
pub(super) fn range_literal_holding(sql: &str, v: Option<&str>) -> Option<usize> {
    let holds = |l: &str| {
        let l = l.trim();
        let inner = l
            .strip_prefix(['[', '('])
            .and_then(|l| l.strip_suffix([']', ')']));
        let bound = |b: &str| v.is_none_or(|v| b.trim().trim_matches('"') == v);
        inner.is_some_and(|i| i.split(',').any(bound))
    };
    // or a range of a multirange literal, which its range text names
    let within = |l: &str| {
        let l = l.trim();
        l.starts_with('{') && l.contains(['[', '(']) && v.is_none_or(|v| l.contains(v))
    };
    let holds = |l: &str| holds(l) || within(l);
    spg_sql::parser::string_literal_position_where(sql, spg_sql::lexer::Dialect::PG, holds)
}

fn reg_cast_literal_where(sql: &str, pick: &dyn Fn(&str) -> bool) -> Option<usize> {
    use spg_sql::lexer::Token;
    let (tokens, offsets) =
        spg_sql::lexer::tokenize_with_offsets(sql, spg_sql::lexer::Dialect::PG).ok()?;
    let cast = |w: &[Token]| matches!(w, [Token::String(s), Token::DoubleColon, Token::Ident(t)] if t.starts_with("reg") && pick(s));
    let i = tokens.windows(3).position(cast)?;
    let off = *offsets.get(i)?;
    sql.is_char_boundary(off)
        .then(|| sql[..off].chars().count() + 1)
}

/// An error that states its own code (RAISE, a setting's check) or comes
/// from inside a called routine carries no position in PostgreSQL, but a
/// reg* literal of this statement that its type's input refused does.
pub(in crate::pgwire) fn raised_position(e: &spg_engine::EngineError, sql: &str) -> Option<usize> {
    let msg = crate::pgwire::engine_error_to_wire(e).1;
    let msg = crate::strip_internal_error_prefixes(&msg);
    // a jsonpath's refusal states its code and still sits under its literal
    let as_jsonpath = |s: &str| spg_engine::json::jsonpath_input_error(s).as_deref() == Some(msg);
    if let Some(at) = spg_sql::parser::string_literal_position_where(sql, super::PG, as_jsonpath) {
        return Some(last_copy(sql, at).unwrap_or(at));
    }
    // XML content an input refused, unless XMLPARSE read it, which PG
    // points nowhere for
    let as_xml = |s: &str| spg_engine::eval::xpath::content_message(s).as_deref() == Some(msg);
    if let Some(at) = spg_sql::parser::string_literal_position_where(sql, super::PG, as_xml) {
        let before = sql[..at.saturating_sub(1)].trim_end().to_ascii_lowercase();
        return (!before.ends_with("content") && !before.ends_with("document")).then_some(at);
    }
    if let Some(at) = crate::pgwire::field_position::repeated_query(sql, msg) {
        return Some(at);
    }
    if msg == "row expansion via \"*\" is not supported here" {
        return row_expansion(sql);
    }
    if let Some(site) = super::aggregates::misplaced_call(e) {
        return site.position(sql);
    }
    reg_input_position(sql, msg)
}

/// Inside the `(` that opens the first `(…).*` of `sql`, where PostgreSQL
/// places its refusal of a row expansion.
fn row_expansion(sql: &str) -> Option<usize> {
    use spg_sql::lexer::Token;
    let (tokens, offsets) = spg_sql::lexer::tokenize_with_offsets(sql, super::PG).ok()?;
    let star = |w: &[Token]| matches!(w, [Token::RParen, Token::Dot, Token::Star]);
    let close = tokens.windows(3).position(star)?;
    let mut depth = 0usize;
    let open = (0..=close).rev().find(|&i| {
        match tokens[i] {
            Token::RParen => depth += 1,
            Token::LParen => depth -= 1,
            _ => {}
        }
        depth == 0
    })?;
    let off = *offsets.get(open + 1)?;
    sql.is_char_boundary(off)
        .then(|| sql[..off].chars().count() + 1)
}

/// The last place the literal at `at` is written again: where a statement
/// repeats a text, the one read as the type comes after its other uses.
fn last_copy(sql: &str, at: usize) -> Option<usize> {
    let rest = sql.get(at..)?;
    let mut end = 1;
    while let Some(q) = rest[end..].find('\'') {
        end += q + 1;
        if !rest[end..].starts_with('\'') {
            break;
        }
        end += 1;
    }
    rest.rfind(&rest[..end]).map(|i| at + i)
}

/// A reg* literal its type's input refused, under the literal: a name of
/// bad syntax or of too many parts, which the message does not repeat, or
/// a quoted name nothing has, which no identifier in the text spells.
pub(super) fn reg_input_position(sql: &str, msg: &str) -> Option<usize> {
    use spg_engine::eval::relation_name::refusal;
    // the literal that reads this way, as a relation's or a routine's name
    let refused = |s: &str| {
        ["relation", "qualified"]
            .iter()
            .any(|w| refusal(s, w).as_deref() == Some(msg))
    };
    if let Some(at) = reg_cast_literal_where(sql, &refused) {
        return Some(at);
    }
    let (_, named) = msg.strip_suffix(" does not exist")?.split_once('"')?;
    let named = named.strip_suffix('"')?;
    // the name with quotes of its own, or quoted to keep its case
    let quoted = format!("\"{}\"", named.replace('"', "\"\""));
    reg_cast_literal_where(sql, &|s| (s == named && s.contains('"')) || s == quoted)
}

/// The ways a cast target PostgreSQL names `to` may be written after `::`.
pub(super) fn cast_spellings(to: &str) -> Vec<&str> {
    // an array target is written as its element's name and `[]`
    let to = to.strip_suffix("[]").unwrap_or(to);
    let more: &[&str] = match to {
        "integer" => &["int4", "int"],
        "bigint" => &["int8"],
        "smallint" => &["int2"],
        "boolean" => &["bool"],
        "real" => &["float4"],
        "double precision" => &["float8", "float", "double"],
        "numeric" => &["decimal"],
        "timestamp without time zone" => &["timestamp"],
        "timestamp with time zone" => &["timestamptz", "timestamp"],
        "time without time zone" => &["time"],
        "time with time zone" => &["timetz", "time"],
        "bit varying" => &["varbit", "bit"],
        _ => &[],
    };
    core::iter::once(to).chain(more.iter().copied()).collect()
}

/// The 1-based position of a literal reading `v` that is cast straight to
/// `to` (`'abc'::int`, `('abc')::pg_catalog.int4`, `CAST('abc' AS int)`):
/// the one a refusal of `v` as `to` is about when another literal reads `v`
/// too.
pub(super) fn literal_cast_to(sql: &str, v: &str, to: &str) -> Option<usize> {
    use spg_sql::lexer::Token;
    let (tokens, offsets) =
        spg_sql::lexer::tokenize_with_offsets(sql, spg_sql::lexer::Dialect::PG).ok()?;
    let spellings = cast_spellings(to);
    let named = |t: &Token| {
        let name = match t {
            Token::Ident(n) => Some(n.as_str()),
            other => spg_sql::lexer::keyword_text(other),
        };
        name.is_some_and(|n| spellings.iter().any(|s| s.eq_ignore_ascii_case(n)))
    };
    let catalog = |t: &Token| matches!(t, Token::Ident(n) if n.eq_ignore_ascii_case("pg_catalog"));
    let cast_to = |i: usize| {
        let opened = i > 0 && matches!(tokens[i - 1], Token::LParen);
        // `('abc')::int`, not a call's argument (`f('abc')::int`)
        let call = i > 1 && matches!(tokens[i - 2], Token::Ident(_));
        let wrapped = opened && !call && matches!(tokens.get(i + 1), Some(Token::RParen));
        match tokens.get(i + 1 + usize::from(wrapped)..) {
            Some([Token::DoubleColon, q, Token::Dot, t, ..]) => catalog(q) && named(t),
            Some([Token::DoubleColon, t, rest @ ..]) => {
                named(t) && !matches!(rest.first(), Some(Token::Dot))
            }
            Some([Token::As, t, ..]) => opened && named(t),
            _ => false,
        }
    };
    let i = (0..tokens.len())
        .find(|&i| matches!(&tokens[i], Token::String(s) if s == v) && cast_to(i))?;
    let off = *offsets.get(i)?;
    sql.is_char_boundary(off)
        .then(|| sql[..off].chars().count() + 1)
}

/// Whether the literal at the 1-based `at` is cast with `::` to a type
/// other than `to`.
pub(super) fn cast_elsewhere(sql: &str, at: usize, to: &str) -> bool {
    use spg_sql::lexer::Token;
    let Ok((tokens, offsets)) =
        spg_sql::lexer::tokenize_with_offsets(sql, spg_sql::lexer::Dialect::PG)
    else {
        return false;
    };
    let Some(i) = offsets
        .iter()
        .position(|&o| sql.is_char_boundary(o) && sql[..o].chars().count() + 1 == at)
    else {
        return false;
    };
    match tokens.get(i + 1..) {
        // a qualified name is left alone
        Some([Token::DoubleColon, Token::Ident(t), rest @ ..])
            if !matches!(rest.first(), Some(Token::Dot)) =>
        {
            // a name no built-in has is a domain over `to`, cast where it is written
            !cast_spellings(to).iter().any(|s| s.eq_ignore_ascii_case(t))
                && spg_engine::type_names::is_builtin(t)
        }
        _ => false,
    }
}

/// Whether some literal of `sql` reading `v` is cast with `::` to a type
/// other than `to` while the one found at `at` is not cast: then the refused
/// one may be read when the statement runs, with no position, and the first
/// literal reading `v` is not certainly it.
pub(super) fn some_cast_elsewhere(sql: &str, at: usize, v: &str, to: &str) -> bool {
    use spg_sql::lexer::Token;
    let Ok((tokens, offsets)) =
        spg_sql::lexer::tokenize_with_offsets(sql, spg_sql::lexer::Dialect::PG)
    else {
        return false;
    };
    // one cast where it is written is the one refused (`'x'::int`)
    let found = offsets
        .iter()
        .position(|&o| sql[..o].chars().count() + 1 == at);
    if found.is_some_and(|i| matches!(tokens.get(i + 1), Some(Token::DoubleColon))) {
        return false;
    }
    (tokens.iter().zip(&offsets))
        .filter(|(t, _)| matches!(t, Token::String(s) if s == v))
        .any(|(_, &o)| cast_elsewhere(sql, sql[..o].chars().count() + 1, to))
}

/// A vector's input refusal: under the first literal refused alike, unless
/// that literal is cast to another type first.
pub(super) fn vector_input_position(sql: &str, msg: &str) -> Option<usize> {
    use spg_engine::eval::vector_text::input_refusal;
    let same = |s: &str| {
        [false, true]
            .into_iter()
            .any(|half| input_refusal(s, half).as_deref() == Some(msg))
    };
    let at = spg_sql::parser::string_literal_position_where(sql, super::PG, same)?;
    let ty = if msg.contains("halfvec") {
        "halfvec"
    } else {
        "vector"
    };
    (!cast_elsewhere(sql, at, ty)).then_some(at)
}

/// The refusals of a literal's text that name it after one of these, the
/// caret going under that literal.
pub(super) const LITERAL_REFUSALS: [&str; 10] = [
    "interval field value out of range: ",
    "malformed array literal: ",
    "malformed range literal: ",
    "malformed multirange literal: ",
    "wrong position info in tsvector: ",
    "syntax error in tsvector: ",
    "there is no escaped character: ",
    "date/time field value out of range: ",
    "timestamp out of range: ",
    "date out of range: ",
];
