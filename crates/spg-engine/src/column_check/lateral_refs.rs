//! A derived table not marked LATERAL reads no FROM item before it.

use alloc::boxed::Box;
use alloc::vec::Vec;

use spg_sql::ast::{ColumnName, CteBody, SelectStatement, TableRef};

use crate::EngineError;

/// PostgreSQL's refusal of a derived table that reads a FROM item before
/// it without being marked LATERAL (`from t, (select t.v) x`), at the
/// reference; every statement nested in `s` is checked too.
pub(super) fn refuse_unmarked(
    s: &SelectStatement,
    cat: &spg_storage::Catalog,
) -> Result<(), EngineError> {
    let items: Vec<&TableRef> = s
        .from
        .iter()
        .flat_map(|f| core::iter::once(&f.primary).chain(f.joins.iter().map(|j| &j.table)))
        .collect();
    for (i, t) in items.iter().enumerate() {
        let Some(body) = t.lateral_subquery.as_deref().filter(|_| !t.lateral) else {
            continue;
        };
        let mut found = None;
        crate::aggregate::outer_aggregates::outside_reads(body, cat, &mut |c, in_arg| {
            if found.is_none() {
                found = refusal(c, in_arg, &items[..i], cat);
            }
        });
        if let Some(e) = found {
            return Err(e);
        }
    }
    let mut nested: Vec<SelectStatement> = Vec::new();
    for e in crate::uncorrelated::own_exprs(s) {
        let _ = e
            .clone()
            .for_each_node_mut::<()>(&mut |_| Ok(()), &mut |sub| {
                nested.push(sub.clone());
                Ok(())
            });
    }
    let ctes = s.ctes.iter().filter_map(|c| match &c.body {
        CteBody::Select(b) => Some(b),
        _ => None,
    });
    let bodies = items.iter().filter_map(|t| t.lateral_subquery.as_deref());
    let unions = s.unions.iter().map(|(_, p)| p);
    for n in nested.iter().chain(ctes).chain(bodies).chain(unions) {
        refuse_unmarked(n, cat)?;
    }
    Ok(())
}

// PostgreSQL leaves out the HINT for a reference in a FROM-position
// call's argument
fn refusal(
    c: &ColumnName,
    in_arg: bool,
    before: &[&TableRef],
    cat: &spg_storage::Catalog,
) -> Option<EngineError> {
    let named = |t: &TableRef| {
        t.alias
            .clone()
            .unwrap_or_else(|| spg_sql::namespace::bare_of(&t.name).into())
    };
    let (msg, what) = match &c.qualifier {
        Some(q) => {
            let q = spg_sql::namespace::bare_of(q);
            before.iter().find(|t| named(t) == q)?;
            let msg = alloc::format!(
                "invalid reference to FROM-clause entry for table \"{q}\"\nDETAIL:  There is an \
                 entry for table \"{q}\", but it cannot be referenced from this part of the query."
            );
            (msg, "table")
        }
        None => {
            let typing = crate::describe_sample::Typing::Static;
            let t = before.iter().find(|t| {
                crate::describe::relation_columns(t, cat, typing, &[], 0)
                    .is_some_and(|cols| cols.iter().any(|col| col.name == c.name))
            })?;
            let (n, t) = (&c.name, named(t));
            let msg = alloc::format!(
                "column \"{n}\" does not exist\nDETAIL:  There is a column named \"{n}\" in table \
                 \"{t}\", but it cannot be referenced from this part of the query."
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
