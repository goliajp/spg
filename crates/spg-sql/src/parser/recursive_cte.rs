//! Where PostgreSQL points a recursive WITH query's refusals: at the token
//! each is about, found in the query's body.

use alloc::string::String;
use alloc::vec::Vec;

use super::{
    AGG_NAMES, ParseError, Parser, expr_has_toplevel_aggregate, select_has_self_ref_in_sublink,
};
use crate::ast::Expr;
use crate::lexer::Token;

impl Parser {
    /// The tokens of the body opening here, up to its closing parenthesis:
    /// parsing the body takes them out of the stream.
    pub(super) fn body_snapshot(&self) -> Vec<Token> {
        let mut depth = 0usize;
        let mut out = Vec::new();
        for t in &self.tokens[self.pos..] {
            match t {
                Token::LParen => depth += 1,
                Token::RParen if depth == 0 => break,
                Token::RParen => depth -= 1,
                Token::Eof => break,
                _ => {}
            }
            out.push(t.clone());
        }
        out
    }
}

// each token of `body`, and whether it stands outside every subquery of it
fn scan(body: &[Token]) -> Vec<(usize, bool)> {
    let mut out = Vec::new();
    let mut parens: Vec<bool> = Vec::new();
    for (i, t) in body.iter().enumerate() {
        match t {
            Token::LParen => parens.push(
                matches!(body.get(i + 1), Some(Token::Select | Token::Values))
                    || matches!(body.get(i + 1), Some(Token::Ident(w)) if w == "with"),
            ),
            Token::RParen => {
                parens.pop();
            }
            _ => {}
        }
        out.push((i, !parens.contains(&true)));
    }
    out
}

/// The first aggregate call of `body`'s recursive term, outside its
/// subqueries.
fn aggregate_at(body: &[Token]) -> Option<usize> {
    let toks = scan(body);
    let union = toks
        .iter()
        .position(|&(i, own)| own && matches!(body[i], Token::Union))?;
    toks[union..].iter().find_map(|&(i, own)| {
        let call = matches!(&body[i], Token::Ident(n) if AGG_NAMES.contains(&n.as_str()))
            && matches!(body.get(i + 1), Some(Token::LParen));
        (own && call).then_some(i)
    })
}

/// The expression after `body`'s own `kw`, `skip` tokens on.
fn clause_at(body: &[Token], kw: fn(&Token) -> bool, skip: usize) -> Option<usize> {
    scan(body)
        .iter()
        .find(|&&(i, own)| own && kw(&body[i]))
        .map(|&(i, _)| i + skip)
}

/// A reference to `name` in the FROM of a subquery of `body`.
fn sublink_ref_at(body: &[Token], name: &str) -> Option<usize> {
    scan(body).iter().find_map(|&(i, own)| {
        let named = matches!(&body[i], Token::Ident(n) | Token::QuotedIdent(n) if n == name);
        let placed = matches!(
            body.get(i.wrapping_sub(1)),
            Some(Token::From | Token::Join | Token::Comma)
        );
        (!own && named && placed).then_some(i)
    })
}

impl Parser {
    /// A recursive WITH query's shape, refused as PostgreSQL refuses it:
    /// ORDER BY, LIMIT or OFFSET in it, an aggregate in its recursive term,
    /// and a reference to itself twice, in its first term, on the nullable
    /// side of an outer join or in a subquery. `start` is where its body
    /// opens.
    pub(super) fn validate_recursive_cte(
        &self,
        cte: &crate::ast::Cte,
        start: usize,
        tokens: &[Token],
    ) -> Result<(), ParseError> {
        // a token of the body, as a position in the statement
        let pos = |i: Option<usize>| i.map_or(self.pos, |i| start + i);
        use crate::ast::{CteBody, SelectStatement};
        if !cte.recursive {
            return Ok(());
        }
        let CteBody::Select(body) = &cte.body else {
            return Ok(());
        };
        // A recursive CTE body is `base UNION [ALL] recursive [UNION …]`;
        // check the anchor and every peer term.
        // each at the expression after its keyword
        let terms = || core::iter::once(body).chain(body.unions.iter().map(|(_, u)| u));
        for (clause, set, kw, skip) in [
            (
                "ORDER BY",
                terms().any(|s| !s.order_by.is_empty()),
                (|t| matches!(t, Token::Order)) as fn(&Token) -> bool,
                2,
            ),
            (
                "LIMIT",
                terms().any(|s| s.limit.is_some()),
                |t| matches!(t, Token::Limit),
                1,
            ),
            (
                "OFFSET",
                terms().any(|s| s.offset.is_some()),
                |t| matches!(t, Token::Offset),
                1,
            ),
        ] {
            if set {
                let at = pos(clause_at(tokens, kw, skip));
                let msg = alloc::format!("{clause} in a recursive query is not implemented");
                return Err(self.err_at(at, msg));
            }
        }
        let at = |t: &crate::ast::TableRef| t.token.index().unwrap_or(self.pos);
        fn refs<'a>(s: &'a SelectStatement, name: &str) -> Vec<&'a crate::ast::TableRef> {
            let from = s.from.iter();
            from.flat_map(|f| core::iter::once(&f.primary).chain(f.joins.iter().map(|j| &j.table)))
                .filter(|t| t.name.eq_ignore_ascii_case(name))
                .collect()
        }
        let self_refs = |s: &SelectStatement| -> usize {
            let Some(from) = &s.from else {
                return 0;
            };
            let mut n = usize::from(from.primary.name.eq_ignore_ascii_case(&cte.name));
            for j in &from.joins {
                if j.table.name.eq_ignore_ascii_case(&cte.name) {
                    n += 1;
                }
            }
            n
        };
        if let Some(second) = body
            .unions
            .iter()
            .find_map(|(_, u)| refs(u, &cte.name).get(1).copied())
        {
            return Err(self.err_at(
                at(second),
                alloc::format!(
                    "recursive reference to query \"{}\" must not appear more than once",
                    cte.name
                ),
            ));
        }
        // v7.39 (round 145, parse_cte.c) — the remaining well-formedness rules
        // apply only when the body actually references itself (a non-self-
        // referencing CTE under WITH RECURSIVE may use any set-op shape).
        let anchor_refs = self_refs(body);
        let union_refs = body.unions.iter().any(|(_, u)| self_refs(u) > 0);
        if anchor_refs > 0 || union_refs {
            // Shape: the top level must be UNION [ALL] arms only. A self-ref
            // under INTERSECT / EXCEPT (or with no set-op at all) is PG's
            // "does not have the form" error — SPG used to compute a value.
            if body.unions.is_empty()
                || body.unions.iter().any(|(k, _)| {
                    !matches!(
                        k,
                        crate::ast::UnionKind::Distinct | crate::ast::UnionKind::All
                    )
                })
            {
                return Err(self.err(alloc::format!(
                    "recursive query \"{}\" does not have the form non-recursive-term \
                     UNION [ALL] recursive-term",
                    cte.name
                )));
            }
            if let Some(first) = refs(body, &cte.name).first() {
                return Err(self.err_at(at(first), alloc::format!(
                    "recursive reference to query \"{}\" must not appear within its non-recursive term",
                    cte.name
                )));
            }
        }
        let is_self = |t: &crate::ast::TableRef| t.name.eq_ignore_ascii_case(&cte.name);
        for (_, u) in &body.unions {
            if self_refs(u) == 0 {
                continue;
            }
            // The self-reference must not sit on the nullable side of an outer
            // join (LEFT: right side; RIGHT: everything before it; FULL: both).
            if let Some(from) = &u.from {
                for (i, j) in from.joins.iter().enumerate() {
                    let left_has_self = is_self(&from.primary)
                        || from.joins[..i].iter().any(|pj| is_self(&pj.table));
                    let left = || {
                        core::iter::once(&from.primary)
                            .chain(from.joins[..i].iter().map(|pj| &pj.table))
                            .find(|t| is_self(t))
                    };
                    let violated = match j.kind {
                        crate::ast::JoinKind::Left => is_self(&j.table).then_some(&j.table),
                        crate::ast::JoinKind::Right => left(),
                        crate::ast::JoinKind::FullOuter => {
                            left().or(is_self(&j.table).then_some(&j.table))
                        }
                        _ => None,
                    };
                    if let Some(t) = violated {
                        return Err(self.err_at(at(t), alloc::format!(
                            "recursive reference to query \"{}\" must not appear within an outer join",
                            cte.name
                        )));
                    }
                }
            }
            // No aggregates at the top level of the recursive term (SPG used
            // to run them and surface a misleading downstream error).
            let mut items_and_having: Vec<&Expr> = Vec::new();
            for it in &u.items {
                if let crate::ast::SelectItem::Expr { expr, .. } = it {
                    items_and_having.push(expr);
                }
            }
            if let Some(h) = &u.having {
                items_and_having.push(h);
            }
            if items_and_having
                .into_iter()
                .any(expr_has_toplevel_aggregate)
            {
                return Err(self.err_at(
                    pos(aggregate_at(tokens)),
                    String::from(
                        "aggregate functions are not allowed in a recursive query's recursive term",
                    ),
                ));
            }
        }
        // A self-reference inside a sublink expression (EXISTS / IN / scalar
        // subquery) anywhere in the body is rejected; a plain FROM derived
        // table is legal in PG and untouched here.
        let mut all_terms: Vec<&SelectStatement> = alloc::vec![body];
        all_terms.extend(body.unions.iter().map(|(_, u)| u));
        for term in all_terms {
            if select_has_self_ref_in_sublink(term, &cte.name) {
                let at = pos(sublink_ref_at(tokens, &cte.name));
                return Err(self.err_at(
                    at,
                    alloc::format!(
                        "recursive reference to query \"{}\" must not appear within a subquery",
                        cte.name
                    ),
                ));
            }
        }
        Ok(())
    }
}
