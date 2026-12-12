//! The columns of which relations a SELECT reads, for the read gate.

use alloc::string::String;

use spg_sql::ast::{ColumnName, Expr, FromClause, SelectItem, SelectStatement, TableRef};

use super::{ColRead, bare_table_ref};
use crate::Engine;

/// The FROM an UPDATE / DELETE gate reads its WHERE and RETURNING against:
/// the target under the name the statement reads it by, so `x.secret` in
/// `UPDATE d AS x … WHERE x.secret = …` is a read of `d.secret`.
pub(super) fn written_target(table: &str, alias: &Option<String>) -> FromClause {
    let mut primary = bare_table_ref(String::from(table));
    primary.alias = alias.clone();
    FromClause {
        primary,
        joins: alloc::vec::Vec::new(),
    }
}

impl Engine {
    /// Which columns of which base tables a SELECT reads: a qualified name by
    /// the FROM's aliases, an unqualified one by every table at its level
    /// with such a column (exact for a legal query); subqueries recurse.
    pub(crate) fn collect_select_reads(
        &self,
        stmt: &SelectStatement,
        into: &mut alloc::collections::BTreeMap<String, ColRead>,
    ) {
        let cat = self.active_catalog();
        // This level's base tables, and the aliases that name them.
        let mut bases: alloc::vec::Vec<(String, Option<String>)> = alloc::vec::Vec::new();
        let mut note = |t: &TableRef,
                        into: &mut alloc::collections::BTreeMap<String, ColRead>,
                        this: &Self| {
            if let Some(sub) = &t.lateral_subquery {
                this.collect_select_reads(sub, into);
                return None;
            }
            if !t.names_a_relation() {
                return None;
            }
            // the relation the reference bound: a written `public.t` stays
            // public's when the path has moved to another `t` since
            let key = crate::bind_names::written_key(cat, t.name.clone(), t.qualified);
            let alias = (t.alias.clone()).or_else(|| (key != t.name).then(|| t.name.clone()));
            into.entry(key.clone()).or_default();
            Some((key, alias))
        };
        if let Some(from) = &stmt.from {
            if let Some(b) = note(&from.primary, into, self) {
                bases.push(b);
            }
            for j in &from.joins {
                if let Some(b) = note(&j.table, into, self) {
                    bases.push(b);
                }
            }
        }
        // a view is read whole, so any unqualified column may be its own
        let owns = |table: &str, col: &str| -> bool {
            cat.view(table).is_some()
                || cat.get(table).is_some_and(|t| {
                    t.schema()
                        .columns
                        .iter()
                        .any(|c| c.name.eq_ignore_ascii_case(col))
                })
        };
        let mut add_col =
            |c: &ColumnName, into: &mut alloc::collections::BTreeMap<String, ColRead>| {
                match &c.qualifier {
                    Some(q) => {
                        // The qualifier is a table name or an alias of one.
                        let target = bases.iter().find(|(t, a)| {
                            a.as_deref().is_some_and(|a| a.eq_ignore_ascii_case(q))
                                || t.eq_ignore_ascii_case(q)
                        });
                        if let Some((t, _)) = target {
                            into.entry(t.clone())
                                .or_default()
                                .cols
                                .insert(c.name.clone());
                        }
                    }
                    None => {
                        let mut column = false;
                        for (t, _) in &bases {
                            if owns(t, &c.name) {
                                column = true;
                                into.entry(t.clone())
                                    .or_default()
                                    .cols
                                    .insert(c.name.clone());
                            }
                        }
                        // a name no column takes is a table's whole row, every column of it
                        let named = |(t, a): &&(String, Option<String>)| {
                            let name = a.as_deref().unwrap_or(spg_sql::namespace::relname(t));
                            name.eq_ignore_ascii_case(&c.name)
                        };
                        if let Some((t, _)) = bases.iter().find(named).filter(|_| !column) {
                            into.entry(t.clone()).or_default().all = true;
                        }
                    }
                }
            };
        // `SELECT *` reaches every column of every base table at this level.
        if stmt.items.iter().any(|i| matches!(i, SelectItem::Wildcard)) {
            for (t, _) in &bases {
                into.entry(t.clone()).or_default().all = true;
            }
        }
        let mut walk = |e: &Expr, into: &mut alloc::collections::BTreeMap<String, ColRead>| {
            self.walk_expr_reads(e, &mut add_col, into);
        };
        for item in &stmt.items {
            if let SelectItem::Expr { expr, .. } = item {
                walk(expr, into);
            }
        }
        if let Some(w) = &stmt.where_ {
            walk(w, into);
        }
        if let Some(h) = &stmt.having {
            walk(h, into);
        }
        if let Some(gs) = &stmt.group_by {
            for g in gs {
                walk(g, into);
            }
        }
        for o in &stmt.order_by {
            walk(&o.expr, into);
        }
        if let Some(from) = &stmt.from {
            for j in &from.joins {
                if let Some(on) = &j.on {
                    walk(on, into);
                }
            }
        }
        for (_, peer) in &stmt.unions {
            self.collect_select_reads(peer, into);
        }
        // a view's body was checked, as its owner, where the view was read
        for cte in stmt.ctes.iter().filter(|c| c.view.is_none()) {
            if let Some(s) = cte.body.as_select() {
                self.collect_select_reads(s, into);
            }
        }
    }

    /// The expression half of `collect_select_reads`: hand every column
    /// reference to `add_col`, and recurse into subqueries with their own level.
    /// Every kind of node is walked: a column read inside one this missed was
    /// never checked (`string_agg(secret, ',' ORDER BY secret)` read it).
    fn walk_expr_reads(
        &self,
        e: &Expr,
        add_col: &mut impl FnMut(&ColumnName, &mut alloc::collections::BTreeMap<String, ColRead>),
        into: &mut alloc::collections::BTreeMap<String, ColRead>,
    ) {
        let mut subs: alloc::vec::Vec<&SelectStatement> = alloc::vec::Vec::new();
        let walked = e.for_each_node::<core::convert::Infallible>(
            &mut |n| {
                if let Expr::Column(c) = n {
                    add_col(c, into);
                }
                Ok(())
            },
            &mut |s| {
                subs.push(s);
                Ok(())
            },
        );
        let Ok(()) = walked;
        for s in subs {
            self.collect_select_reads(s, into);
        }
    }
}
