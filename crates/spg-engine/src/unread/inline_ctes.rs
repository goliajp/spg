//! A WITH query PostgreSQL 18.6 reads in place rather than running first:
//! a SELECT that does not read itself, not written MATERIALIZED, read once
//! or written NOT MATERIALIZED, and calling nothing volatile. Read in place, only the
//! rows and columns the query asks for are computed, so `WITH c AS
//! (SELECT 1/0 x) SELECT 1 WHERE EXISTS (SELECT * FROM c)` is 1.

use alloc::boxed::Box;
use alloc::collections::BTreeSet;
use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{CteBody, Expr, SelectStatement, TableRef};
use spg_storage::Catalog;

/// Each SELECT in `s`, `s` first: its WITH queries, FROM items, set
/// operations and the subqueries of its expressions.
fn each_select(s: &mut SelectStatement, f: &mut dyn FnMut(&mut SelectStatement)) {
    f(s);
    for c in &mut s.ctes {
        if let CteBody::Select(b) = &mut c.body {
            each_select(b, f);
        }
    }
    if let Some(from) = &mut s.from {
        let items =
            core::iter::once(&mut from.primary).chain(from.joins.iter_mut().map(|j| &mut j.table));
        for t in items {
            if let Some(q) = t.lateral_subquery.as_deref_mut() {
                each_select(q, f);
            }
        }
    }
    for (_, peer) in &mut s.unions {
        each_select(peer, f);
    }
    let _ = crate::substitute::walk_select_exprs_mut(s, &mut |e: &mut Expr| {
        e.for_each_subquery_mut(&mut |q| {
            each_select(q, f);
            Ok(())
        })
    });
}

/// The FROM items of `s` that name the WITH query `name`.
fn refs_in<'a>(s: &'a mut SelectStatement, name: &str) -> impl Iterator<Item = &'a mut TableRef> {
    let from = s.from.as_mut();
    let items = from.into_iter().flat_map(|f| {
        core::iter::once(&mut f.primary).chain(f.joins.iter_mut().map(|j| &mut j.table))
    });
    items.filter(move |t| t.names_a_relation() && !t.qualified && t.name.eq_ignore_ascii_case(name))
}

/// Whether a SELECT in `body` locks the rows it reads.
fn locks(body: &SelectStatement) -> bool {
    let mut any = false;
    each_select(&mut body.clone(), &mut |q| any |= q.locking.is_some());
    any
}

/// Whether `body` calls a function that is not immutable or stable.
fn volatile(cat: &Catalog, body: &SelectStatement) -> bool {
    use spg_sql::lexer::Token;
    let tokens = spg_sql::lexer::tokenize(&alloc::format!("{body}")).unwrap_or_default();
    tokens.windows(2).any(|w| match w {
        [Token::Ident(f), Token::LParen] => {
            crate::mutable_builtins::is_mutable_builtin(f)
                || cat
                    .functions_on_path(f)
                    .iter()
                    .any(|d| d.volatility == spg_storage::FN_VOLATILE)
        }
        _ => false,
    })
}

/// The WITH queries of `s` a name would change its meaning by: one before it
/// reads the relation of its name, or it reads that of one after it.
fn read_past(s: &SelectStatement) -> Vec<String> {
    let mut past = Vec::new();
    if s.ctes.len() < 2 || s.ctes[0].recursive {
        return past;
    }
    for (i, c) in s.ctes.iter().enumerate() {
        let Some(body) = c.body.as_select() else {
            continue;
        };
        let mut read: BTreeSet<String> = BTreeSet::new();
        each_select(&mut body.clone(), &mut |q| {
            let from = q.from.iter();
            let items = from
                .flat_map(|f| core::iter::once(&f.primary).chain(f.joins.iter().map(|j| &j.table)));
            let named = items.filter(|t| t.names_a_relation() && !t.qualified);
            read.extend(named.map(|t| t.name.to_ascii_lowercase()));
        });
        for later in &s.ctes[i + 1..] {
            if read.contains(&later.name.to_ascii_lowercase()) {
                past.extend([c.name.clone(), later.name.clone()]);
            }
        }
    }
    past
}

/// Read in place each WITH query of `s` PostgreSQL would.
pub(super) fn inline_ctes(cat: &Catalog, s: &mut SelectStatement) {
    let past = read_past(s);
    let mut i = 0;
    while i < s.ctes.len() {
        let c = &s.ctes[i];
        let CteBody::Select(body) = &c.body else {
            i += 1;
            continue;
        };
        let _ = body;
        let name = c.name.clone();
        // its references, and the WITH queries of the name: another one hides it
        let (mut count, mut declared) = (0, 0);
        each_select(s, &mut |q| {
            count += refs_in(q, &name).count();
            declared += q
                .ctes
                .iter()
                .filter(|o| o.name.eq_ignore_ascii_case(&name))
                .count();
        });
        let c = &s.ctes[i];
        let body = match &c.body {
            CteBody::Select(b) => b,
            _ => unreachable!("matched above"),
        };
        // RECURSIVE is said of the whole WITH; a query that reads itself is run first
        let mut own = body.clone();
        let mut reads_itself = 0;
        each_select(&mut own, &mut |q| reads_itself += refs_in(q, &name).count());
        let inline = reads_itself == 0
            && !past.contains(&name)
            && c.materialized != Some(true)
            && (c.materialized == Some(false) || count == 1)
            && declared == 1
            && !locks(body)
            && !volatile(cat, body);
        if !inline {
            i += 1;
            continue;
        }
        let c = s.ctes.remove(i);
        let CteBody::Select(body) = c.body else {
            unreachable!("matched above")
        };
        let columns = c.column_overrides;
        each_select(s, &mut |q| {
            for t in refs_in(q, &name) {
                // under its own name still, so a reference past an alias is told it is hidden
                let alias = t.alias.clone().unwrap_or_else(|| String::from(&*name));
                *t = TableRef {
                    name: String::from(&*name),
                    alias: Some(alias),
                    lateral_subquery: Some(Box::new(body.clone())),
                    unnest_column_aliases: columns.clone(),
                    ..TableRef::default()
                };
            }
        });
    }
}
