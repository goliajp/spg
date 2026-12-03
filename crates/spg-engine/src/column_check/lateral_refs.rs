//! A derived table not marked LATERAL reads no FROM item before it.

use alloc::boxed::Box;
use alloc::vec::Vec;

use spg_sql::ast::{ColumnName, CteBody, SelectStatement, TableRef};

use crate::EngineError;
use crate::eval::EvalError;
use crate::from_names::{Item, Level, Names, Place, With};

/// The refusal of a derived table that reads a FROM item before
/// it without being marked LATERAL (`from t, (select t.v) x`), at the
/// reference, unless a statement around `s` supplies it: `at` is where `s`
/// stands. Every statement nested in `s` is checked too.
pub(super) fn refuse_unmarked(
    s: &SelectStatement,
    names: Names<'_>,
    at: Place<'_>,
) -> Result<(), EngineError> {
    if !has_unmarked(s) {
        return Ok(());
    }
    let queries = &names.with(&s.ctes, at.with);
    let outer = Place {
        with: Some(&With {
            queries,
            outer: at.with,
        }),
        ..at
    };
    let items: Vec<&TableRef> = crate::from_names::tables(s).collect();
    let from: Vec<Item> = (items.iter()).map(|t| names.item(t, outer.with)).collect();
    for (i, t) in items.iter().enumerate() {
        let Some(body) = t.lateral_subquery.as_deref() else {
            continue;
        };
        let level = Some(&Level {
            from: &from[..i],
            outer: at.level,
        });
        if t.lateral {
            refuse_unmarked(body, names, Place { level, ..outer })?;
            continue;
        }
        let mut found = None;
        crate::aggregate::outer_aggregates::outside_reads(body, names, &mut |c, in_arg| {
            if found.is_none() && !at.may_supply(names, c) {
                found = refusal(c, in_arg, &from[..i], names);
            }
        });
        match found {
            Some(e) => return Err(e),
            None => refuse_unmarked(body, names, outer)?,
        }
    }
    let level = Some(&Level {
        from: &from,
        outer: at.level,
    });
    for n in &nested(s) {
        refuse_unmarked(n, names, Place { level, ..outer })?;
    }
    for n in with_and_unions(s) {
        refuse_unmarked(n, names, outer)?;
    }
    Ok(())
}

/// Whether `s` or a statement nested in it has a derived table after another
/// FROM item and not marked LATERAL, the only one refused.
fn has_unmarked(s: &SelectStatement) -> bool {
    let mut bodies = crate::from_names::tables(s)
        .enumerate()
        .filter_map(|(i, t)| {
            let body = t.lateral_subquery.as_deref()?;
            Some(i > 0 && !t.lateral || has_unmarked(body))
        });
    bodies.any(|b| b) || with_and_unions(s).any(has_unmarked) || nested(s).iter().any(has_unmarked)
}

/// The subqueries of the expressions of `s`.
fn nested(s: &SelectStatement) -> Vec<SelectStatement> {
    let mut out = Vec::new();
    let own = crate::uncorrelated::own_exprs(s).into_iter();
    for e in own.filter(|e| crate::expr_has_subquery(e)) {
        let on_sub = &mut |sub: &mut SelectStatement| {
            out.push(sub.clone());
            Ok(())
        };
        let _ = e.clone().for_each_node_mut::<()>(&mut |_| Ok(()), on_sub);
    }
    out
}

fn with_and_unions(s: &SelectStatement) -> impl Iterator<Item = &SelectStatement> {
    let ctes = s.ctes.iter().filter_map(|c| match &c.body {
        CteBody::Select(b) => Some(b),
        _ => None,
    });
    ctes.chain(s.unions.iter().map(|(_, p)| p))
}

const DETAIL: &str = "but it cannot be referenced from this part of the query.";

/// Whether `e` is PostgreSQL's refusal here. A subquery run on its own ends
/// in it where the statement around it would supply the name.
pub(crate) fn reads_item_beside(e: &EngineError) -> bool {
    matches!(e, EngineError::At { inner, .. }
        if matches!(&**inner, EngineError::Unsupported(m) if m.contains(DETAIL)))
}

// PostgreSQL leaves out the HINT for a reference in a FROM-position
// call's argument
fn refusal(c: &ColumnName, in_arg: bool, before: &[Item], names: Names<'_>) -> Option<EngineError> {
    let t = (before.iter()).find(|t| names.supplied(c, core::slice::from_ref(t)))?;
    if names.mysql {
        let (name, token) = (c.name.clone(), c.token);
        return Some(EngineError::Eval(match &c.qualifier {
            Some(q) => EvalError::UnknownQualifier {
                qualifier: q.clone(),
                column: name,
                token,
            },
            None => EvalError::ColumnNotFound { name, token },
        }));
    }
    let (n, t) = (&c.name, &t.name);
    let (msg, what) = match &c.qualifier {
        Some(_) => {
            let msg = alloc::format!(
                "invalid reference to FROM-clause entry for table \"{t}\"\nDETAIL:  There is an \
                 entry for table \"{t}\", {DETAIL}"
            );
            (msg, "table")
        }
        None => {
            let msg = alloc::format!(
                "column \"{n}\" does not exist\nDETAIL:  There is a column named \"{n}\" in table \
                 \"{t}\", {DETAIL}"
            );
            (msg, "column")
        }
    };
    let hint = alloc::format!(
        "\nHINT:  To reference that {what}, you must mark this subquery with LATERAL."
    );
    let msg = if in_arg { msg } else { msg + &hint };
    Some(EngineError::At {
        token: c.token,
        inner: Box::new(EngineError::Unsupported(msg)),
    })
}
