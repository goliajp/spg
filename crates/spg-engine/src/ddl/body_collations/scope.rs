//! A walk of a SQL-standard routine body that knows what each name is in
//! scope: a FROM item naming a WITH query is no relation, and a column
//! qualifier names the FROM item or target nearest it by that label.
//! PostgreSQL 18.6 keeps such a body parsed, so a renamed table is still
//! read where the body named it, and a WITH query of the old name is not.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{Cte, CteBody, Expr, FromClause, SelectStatement, Statement, TableRef};
use spg_sql::namespace::{bare_of, is_qualified, written_key};

use crate::substitute::walk_select_exprs_mut;

mod dml;

/// Marks a FROM item naming a WITH query while a name edit runs: no
/// relation's name starts with it.
const CTE_MARK: char = '\u{1}';

/// A relation name a walk hands out, and whether it names a WITH query in
/// scope; the callback says whether the item now reads the renamed relation.
type OnRelation<'a> = &'a mut dyn FnMut(&mut String, bool) -> bool;

struct Walk<'a> {
    ctes: Vec<String>,
    /// each query level's labels, innermost last, and whether the label is
    /// the renamed relation's own name
    levels: Vec<Vec<(String, bool)>>,
    relation: OnRelation<'a>,
    /// a qualifier naming the renamed relation, written with its new name
    qualifier: Option<(&'a str, &'a str)>,
    /// told each name a column is read through that names no FROM item in scope
    unbound: Option<&'a mut dyn FnMut(&str)>,
    hit: bool,
}

/// `stmt` with each FROM item naming a WITH query marked, so a name edit
/// leaves it alone; [`unmask_ctes`] takes the marks off.
pub(in crate::ddl) fn mask_ctes(stmt: &mut Statement) {
    let mut mark = |name: &mut String, cte: bool| {
        if cte {
            name.insert(0, CTE_MARK);
        }
        false
    };
    Walk::new(&mut mark, None).statement(stmt);
}

pub(in crate::ddl) fn unmask_ctes(stmt: &mut Statement) {
    let mut unmark = |name: &mut String, _: bool| {
        if name.starts_with(CTE_MARK) {
            name.remove(0);
        }
        false
    };
    Walk::new(&mut unmark, None).statement(stmt);
}

/// The relation written `old` (a key as a body writes it) renamed `new` in
/// `stmt`, with the column qualifiers that name it; a WITH query of that
/// name, and an alias, are left. `true` when something changed.
pub(in crate::ddl) fn rename_relation(stmt: &mut Statement, old: &str, new: &str) -> bool {
    let mut rename = |name: &mut String, cte: bool| {
        let hit = !cte && written_key(name) == old;
        if hit {
            *name = String::from(new);
        }
        hit
    };
    let mut walk = Walk::new(&mut rename, Some((old, new)));
    walk.statement(stmt);
    walk.hit
}

/// Each name `stmt` reads a column through (`x` of `x.a` or `(x).a`) that
/// names no FROM item in scope there, so a routine's parameter: a FROM
/// item's label hides a parameter of the same name.
pub(in crate::ddl) fn unbound_qualifiers(stmt: &mut Statement, unbound: &mut dyn FnMut(&str)) {
    let mut none = |_: &mut String, _: bool| false;
    let mut walk = Walk::new(&mut none, None);
    walk.unbound = Some(unbound);
    walk.statement(stmt);
}

/// Whether `stmt` reads a relation `reads` says yes to: a FROM item, a
/// MERGE source or a DML target, other than a WITH query.
pub(in crate::ddl) fn reads_relation(stmt: &mut Statement, reads: &dyn Fn(&str) -> bool) -> bool {
    let mut read = |name: &mut String, cte: bool| !cte && reads(name);
    let mut walk = Walk::new(&mut read, None);
    walk.statement(stmt);
    walk.hit
}

impl<'a> Walk<'a> {
    fn new(relation: OnRelation<'a>, qualifier: Option<(&'a str, &'a str)>) -> Self {
        Self {
            ctes: Vec::new(),
            levels: Vec::new(),
            relation,
            qualifier,
            unbound: None,
            hit: false,
        }
    }

    fn statement(&mut self, stmt: &mut Statement) {
        match stmt {
            Statement::Select(s) => self.select(s),
            Statement::Insert(i) => self.insert(i),
            Statement::Update(u) => self.update(u),
            Statement::Delete(d) => self.delete(d),
            Statement::Merge(m) => self.merge(m),
            _ => {}
        }
    }

    /// A relation name; `qualified` when written with its schema, which
    /// no WITH query is.
    fn name(&mut self, name: &mut String, qualified: bool) -> bool {
        let cte = !qualified
            && !is_qualified(name)
            && (self.ctes.iter())
                .any(|c| c.eq_ignore_ascii_case(name.trim_start_matches(CTE_MARK)));
        let renamed = (self.relation)(name, cte);
        self.hit |= renamed;
        renamed
    }

    fn label(&mut self, label: String, renamed: bool) {
        if let Some(level) = self.levels.last_mut() {
            level.push((label, renamed));
        }
    }

    /// The WITH list `ctes` brings into scope; RECURSIVE makes each visible
    /// to all of them.
    fn with(&mut self, ctes: &mut [Cte]) {
        if ctes.iter().any(|c| c.recursive) {
            self.ctes.extend(ctes.iter().map(|c| c.name.clone()));
        }
        for c in ctes {
            self.levels.push(Vec::new());
            match &mut c.body {
                CteBody::Select(q) => self.select(q),
                CteBody::Insert(i) => self.insert(i),
                CteBody::Update(u) => self.update(u),
                CteBody::Delete(d) => self.delete(d),
                CteBody::Merge(m) => self.merge(m),
            }
            self.levels.pop();
            if !c.recursive {
                self.ctes.push(c.name.clone());
            }
        }
    }

    fn from(&mut self, from: &mut FromClause) {
        self.table_ref(&mut from.primary);
        for j in &mut from.joins {
            self.table_ref(&mut j.table);
        }
        for on in from.joins.iter_mut().filter_map(|j| j.on.as_mut()) {
            self.expr(on);
        }
    }

    fn table_ref(&mut self, t: &mut TableRef) {
        let relation = t.names_a_relation() && t.lateral_subquery.is_none();
        let label = String::from(t.alias.as_deref().unwrap_or_else(|| bare_of(&t.name)));
        let renamed = relation && self.name(&mut t.name, t.qualified);
        self.label(label, renamed && t.alias.is_none());
        let _ = t.try_for_each_slot_mut::<()>(&mut |slot| {
            match slot {
                spg_sql::ast::FromSlot::Expr(e) => self.expr(e),
                spg_sql::ast::FromSlot::Select(q) => self.nested(q),
            }
            Ok(())
        });
    }

    /// A query with its own FROM, inside the current one.
    fn nested(&mut self, q: &mut SelectStatement) {
        self.levels.push(Vec::new());
        self.select(q);
        self.levels.pop();
    }

    fn select(&mut self, s: &mut SelectStatement) {
        let outer = self.ctes.len();
        self.with(&mut s.ctes);
        if self.levels.is_empty() {
            self.levels.push(Vec::new());
        }
        if let Some(from) = &mut s.from {
            self.from(from);
        }
        // the walker reaches WITH queries, FROM items and UNION peers, which
        // are walked here with their own scope
        let (ctes, from, unions) = (
            core::mem::take(&mut s.ctes),
            s.from.take(),
            core::mem::take(&mut s.unions),
        );
        let _ = walk_select_exprs_mut(s, &mut |e| {
            self.expr(e);
            Ok(())
        });
        (s.ctes, s.from, s.unions) = (ctes, from, unions);
        for (_, peer) in &mut s.unions {
            self.nested(peer);
        }
        self.ctes.truncate(outer);
    }

    /// An expression of the current level: its column qualifiers, then its
    /// subqueries, each a level of its own.
    fn expr(&mut self, e: &mut Expr) {
        if let Some(unbound) = self.unbound.as_mut() {
            let levels = &self.levels;
            let labelled = |q: &str| {
                (levels.iter().flatten()).any(|(n, _)| n.eq_ignore_ascii_case(bare_of(q)))
            };
            let _ = e.for_each_node_mut::<()>(
                &mut |n| {
                    let name = match n {
                        Expr::Column(c) => c.qualifier.as_deref(),
                        Expr::FieldAccess { base, .. } => match &**base {
                            Expr::Column(c) if c.qualifier.is_none() => Some(c.name.as_str()),
                            _ => None,
                        },
                        _ => None,
                    };
                    if let Some(q) = name.filter(|q| !is_qualified(q) && !labelled(q)) {
                        unbound(q);
                    }
                    Ok(())
                },
                &mut |_| Ok(()),
            );
        }
        if let Some((old, new)) = self.qualifier {
            let levels = &self.levels;
            let hit = core::cell::Cell::new(false);
            let _ = e.for_each_node_mut::<()>(
                &mut |n| {
                    if let Expr::Column(c) = n
                        && let Some(q) = c.qualifier.as_mut()
                        && names_renamed(levels, q, old)
                    {
                        *q = String::from(if is_qualified(q) { new } else { bare_of(new) });
                        hit.set(true);
                    }
                    Ok(())
                },
                &mut |_| Ok(()),
            );
            self.hit |= hit.get();
        }
        let _ = e.for_each_subquery_mut::<()>(&mut |q| {
            self.nested(q);
            Ok(())
        });
    }
}

/// Whether qualifier `q` names the FROM item nearest it by that label, and
/// that item is the relation written `old`, unaliased.
fn names_renamed(levels: &[Vec<(String, bool)>], q: &str, old: &str) -> bool {
    if is_qualified(q) && written_key(q) != old {
        return false;
    }
    let label = bare_of(q);
    levels
        .iter()
        .rev()
        .find_map(|l| l.iter().rev().find(|(n, _)| n.eq_ignore_ascii_case(label)))
        .is_some_and(|(_, renamed)| *renamed)
}
