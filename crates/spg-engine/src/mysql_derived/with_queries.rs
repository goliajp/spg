//! The WITH queries of a statement read in place: MySQL types a column of
//! one as it types one of a derived table written there.

use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{Cte, CteBody, FromClause, SelectItem, SelectStatement, TableRef};

/// How many reads of a WITH query are put in place: one read twice by
/// another that is read twice doubles at every step.
const READS: usize = 64;

/// `body` with each of its WITH queries in place of the names that read it,
/// so that a name left is a stored relation's; a recursive one, of a name of
/// its own, is the one WITH query of the derived table put there. `None`
/// for a query that is no SELECT, and for more reads than [`READS`].
pub(crate) fn read_in_place(body: &SelectStatement) -> Option<SelectStatement> {
    let mut body = body.clone();
    if body.ctes.is_empty() {
        return Some(body);
    }
    let mut left = READS;
    let mut ready: Vec<Cte> = Vec::new();
    for mut c in core::mem::take(&mut body.ctes) {
        let own = recursive(&c).then(|| c.name.clone());
        let CteBody::Select(q) = &mut c.body else {
            return None;
        };
        let around = ready.iter().filter(|o| Some(&o.name) != own.as_ref());
        place(q, &around.collect::<Vec<_>>(), &mut left)?;
        ready.push(c);
    }
    place(&mut body, &ready.iter().collect::<Vec<_>>(), &mut left)?;
    Some(body)
}

/// Whether `c` may read itself, which takes a UNION.
fn recursive(c: &Cte) -> bool {
    c.recursive
        && matches!(&c.body, CteBody::Select(q) if !q.unions.is_empty() && reads(q, &c.name))
}

/// Whether a FROM item of `s`, at any depth, goes by the name `name`.
fn reads(s: &SelectStatement, name: &String) -> bool {
    let item = |t: &TableRef| match &t.lateral_subquery {
        Some(q) => reads(q, name),
        None => t.name.eq_ignore_ascii_case(name),
    };
    crate::mysql_origins::from_items(s).into_iter().any(item)
        || s.unions.iter().any(|(_, arm)| reads(arm, name))
        || (s.ctes.iter()).any(|c| matches!(&c.body, CteBody::Select(q) if reads(q, name)))
}

/// The derived table that reads `c` under the name `alias`.
fn derived(c: &Cte, alias: Option<&String>) -> Option<TableRef> {
    let CteBody::Select(q) = &c.body else {
        return None;
    };
    let own = recursive(c);
    let body = if own {
        let from = TableRef {
            name: c.name.clone(),
            ..TableRef::default()
        };
        SelectStatement {
            ctes: alloc::vec![c.clone()],
            items: alloc::vec![SelectItem::Wildcard],
            from: Some(FromClause {
                primary: from,
                joins: Vec::new(),
            }),
            ..SelectStatement::default()
        }
    } else {
        q.clone()
    };
    Some(TableRef {
        name: c.name.clone(),
        alias: Some(alias.unwrap_or(&c.name).clone()),
        lateral_subquery: Some(Box::new(body)),
        unnest_column_aliases: if own {
            Vec::new()
        } else {
            c.column_overrides.clone()
        },
        ..TableRef::default()
    })
}

/// Puts `ctes` in place of their names in `s` and the SELECTs its FROM list
/// and its items hold.
fn place(s: &mut SelectStatement, ctes: &[&Cte], left: &mut usize) -> Option<()> {
    let mut seen = ctes.to_vec();
    for c in &mut s.ctes {
        // its own query hides one of the name around it, from itself too
        // when it reads itself
        let hidden = |o: &&Cte| !o.name.eq_ignore_ascii_case(&c.name);
        if recursive(c) {
            seen.retain(hidden);
        }
        let name = c.name.clone();
        if let CteBody::Select(q) = &mut c.body {
            place(q, &seen, left)?;
        }
        seen.retain(|o| !o.name.eq_ignore_ascii_case(&name));
    }
    if seen.is_empty() {
        return Some(());
    }
    let items = (s.from.iter_mut()).flat_map(|f| {
        core::iter::once(&mut f.primary).chain(f.joins.iter_mut().map(|j| &mut j.table))
    });
    for t in items {
        if let Some(q) = t.lateral_subquery.as_deref_mut() {
            place(q, &seen, left)?;
        } else if t.names_a_relation()
            && !t.qualified
            && let Some(c) = seen.iter().find(|c| c.name.eq_ignore_ascii_case(&t.name))
        {
            *left = left.checked_sub(1)?;
            *t = derived(c, t.alias.as_ref())?;
        }
    }
    for (_, arm) in &mut s.unions {
        place(arm, &seen, left)?;
    }
    for item in &mut s.items {
        if let SelectItem::Expr { expr, .. } = item {
            let placed = expr.for_each_subquery_mut(&mut |q| place(q, &seen, left).ok_or(()));
            placed.ok()?;
        }
    }
    Some(())
}

/// Whether `s` reads one of `names` in its FROM list, inside a parenthesised
/// join too.
pub(crate) fn reads_one(s: &SelectStatement, names: &[&Cte]) -> bool {
    (s.from.iter())
        .flat_map(|f| core::iter::once(&f.primary).chain(f.joins.iter().map(|j| &j.table)))
        .any(|t| match &t.lateral_subquery {
            Some(q) => (t.nested_join || t.renamed_relation) && reads_one(q, names),
            None => {
                let named = |c: &&Cte| c.name.eq_ignore_ascii_case(&t.name);
                t.names_a_relation() && !t.qualified && names.iter().any(named)
            }
        })
}
