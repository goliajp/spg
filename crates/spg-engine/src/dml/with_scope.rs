//! One walk over every reference to a relation a statement makes, with what
//! a WITH query's name means there. A name written with its schema means the
//! relation, a statement's target is never a WITH query, and a nested WITH
//! that defines a name again owns it from there on.
//!
//! Statements are taken apart in full, so a field added to one does not
//! compile until the walk says what it holds.

use alloc::borrow::ToOwned;
use alloc::boxed::Box;
use alloc::collections::BTreeSet;
use alloc::string::String;
use alloc::vec::Vec;
use core::convert::Infallible;

use spg_sql::ast::{
    ConflictTargetElem, Cte, CteBody, DeleteStatement, DmlOrderLimit, Expr, FromClause, FromJoin,
    FromSlot, InsertStatement, LimitExpr, MergeAction, MergeStatement, MergeWhenClause,
    OnConflictAction, OnConflictClause, OrderBy, SelectItem, SelectStatement, TableRef,
    UpdateFromSources, UpdateStatement, WrittenDml,
};

/// An old name behind this prefix is met in any case, as a MySQL session
/// compares relation names.
pub(crate) const ANY_CASE: &str = "\u{1}case\u{1}";

/// A reference to a relation.
enum Relation<'a> {
    From(&'a mut TableRef),
    MergeSource(&'a mut String, &'a mut Option<String>),
}

/// What a WITH query's name means at a reference.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Meant {
    /// No list inside the walked part defines it.
    Outside,
    /// A list inside does.
    Inside,
    /// A later query of a nested RECURSIVE list does. The queries of a list
    /// run in the order written, so there are no rows of its to read yet.
    /// None is in scope there in a MySQL session, whose lists read backwards.
    Ahead,
}

/// What the lists around a place define.
type Bound = [(String, bool)];

type Visit<'v> = dyn FnMut(Relation<'_>, Meant, &Bound) + 'v;

pub(crate) struct Walk<'v> {
    any_case: bool,
    /// The names the lists around the current place define, the innermost
    /// last, and whether each is still ahead of it.
    bound: Vec<(String, bool)>,
    visit: &'v mut Visit<'v>,
}

/// What the walk takes apart.
pub(crate) trait Scoped {
    fn walk(&mut self, w: &mut Walk<'_>);
}

pub(crate) fn same(a: &str, b: &str, any_case: bool) -> bool {
    a == b || (any_case && a.eq_ignore_ascii_case(b))
}

fn walk<'v, S: Scoped>(s: &mut S, any_case: bool, visit: &'v mut Visit<'v>) {
    s.walk(&mut Walk {
        any_case,
        bound: Vec::new(),
        visit,
    });
}

/// Move what `s` reads from the outer `old` to `new`.
pub(crate) fn rename<S: Scoped>(s: &mut S, old: &str, new: &str) {
    let (name, any_case) = match old.strip_prefix(ANY_CASE) {
        Some(name) => (name, true),
        None => (old, false),
    };
    walk(s, any_case, &mut |relation, meant, _| {
        let moves = |read: &str| meant == Meant::Outside && same(read, name, any_case);
        match relation {
            // its columns are still qualified by the name it was written as
            Relation::From(t) if !t.qualified && moves(&t.name) => {
                let written = core::mem::replace(&mut t.name, new.to_owned());
                t.alias.get_or_insert(written);
            }
            Relation::MergeSource(source, alias) if moves(source) => {
                let written = core::mem::replace(source, new.to_owned());
                alias.get_or_insert_with(|| spg_sql::namespace::bare_of(&written).to_owned());
            }
            Relation::From(_) | Relation::MergeSource(..) => {}
        }
    });
}

/// The names `s` reads that no list inside it answers for: those of the
/// relations and WITH queries outside, and a query's that is not there yet.
/// It changes nothing: the walk is over `&mut`, and a clone costs as much as a tenth of a statement.
pub(crate) fn free_names<S: Scoped>(s: &mut S, any_case: bool, into: &mut BTreeSet<String>) {
    walk(s, any_case, &mut |relation, meant, _| {
        let name = match relation {
            Relation::From(t) if t.qualified => return,
            Relation::From(t) => &t.name,
            Relation::MergeSource(source, _) => &*source,
        };
        if meant != Meant::Inside {
            into.insert(name.clone());
        }
    });
}

/// Each reference in `s` written `name`, in any case: its address, what it
/// means and the names defined around it. One in another case, where names
/// are compared as written, is as little the outer `name` as one to a list
/// inside, and is given as that.
pub(crate) fn reads<S: Scoped>(
    s: &mut S,
    name: &str,
    any_case: bool,
    each: &mut dyn FnMut(usize, Meant, &Bound),
) {
    walk(s, any_case, &mut |relation, meant, bound| {
        let (written, at) = match relation {
            Relation::From(t) if t.qualified => return,
            Relation::From(t) => (&t.name, core::ptr::from_ref(&*t).addr()),
            Relation::MergeSource(source, _) => (&*source, core::ptr::from_ref(&*source).addr()),
        };
        if same(written, name, true) {
            let named = same(written, name, any_case);
            each(at, if named { meant } else { Meant::Inside }, bound);
        }
    });
}

impl Walk<'_> {
    /// The WITH list of a statement, then the statement it belongs to,
    /// `rest`. A query's own body reads what the name meant before it, but
    /// for a RECURSIVE list, where every query sees every other.
    fn scoped(&mut self, ctes: &mut [Cte], rest: impl FnOnce(&mut Self)) {
        let outside = self.bound.len();
        let any_recursive = ctes.iter().any(|c| c.recursive);
        let forward = any_recursive && !self.any_case;
        if forward {
            let names = ctes.iter().map(|c| (c.name.clone(), true));
            self.bound.extend(names);
        }
        for (i, cte) in ctes.iter_mut().enumerate() {
            let Cte {
                name,
                body,
                recursive: _,
                column_overrides: _,
                search: _,
                cycle: _,
                view: _,
                materialized: _,
            } = cte;
            if forward {
                self.bound[outside + i].1 = false;
            } else if any_recursive {
                self.bound.push((name.clone(), false));
            }
            body.walk(self);
            if !any_recursive {
                self.bound.push((name.clone(), false));
            }
        }
        rest(self);
        self.bound.truncate(outside);
    }

    fn meant(&self, name: &str) -> Meant {
        let mut inner_first = self.bound.iter().rev();
        match inner_first.find(|(n, _)| same(n, name, self.any_case)) {
            None => Meant::Outside,
            Some((_, false)) => Meant::Inside,
            Some((_, true)) => Meant::Ahead,
        }
    }

    fn table(&mut self, t: &mut TableRef) {
        let Ok(()) = t.try_for_each_slot_mut::<Infallible>(&mut |slot| {
            match slot {
                FromSlot::Select(s) => s.walk(self),
                FromSlot::Expr(e) => self.expr(e),
            }
            Ok(())
        });
        if t.names_a_relation() {
            let meant = self.meant(&t.name);
            (self.visit)(Relation::From(t), meant, &self.bound);
        }
    }

    fn expr(&mut self, e: &mut Expr) {
        let Ok(()) = e.for_each_subquery_mut::<Infallible>(&mut |s| {
            s.walk(self);
            Ok(())
        });
    }

    fn exprs<'a>(&mut self, exprs: impl IntoIterator<Item = &'a mut Expr>) {
        exprs.into_iter().for_each(|e| self.expr(e));
    }

    fn assigned(&mut self, assignments: &mut [(String, Expr)]) {
        self.exprs(assignments.iter_mut().map(|(_, e)| e));
    }

    fn items<'a>(&mut self, items: impl IntoIterator<Item = &'a mut SelectItem>) {
        for item in items {
            match item {
                SelectItem::Expr { expr, alias: _ } => self.expr(expr),
                SelectItem::Wildcard | SelectItem::QualifiedWildcard(_) => {}
            }
        }
    }

    fn order(&mut self, order: &mut [OrderBy]) {
        for key in order {
            let OrderBy {
                expr,
                desc: _,
                nulls_first: _,
                collation: _,
            } = key;
            self.expr(expr);
        }
    }

    fn order_limit(&mut self, tail: &mut Option<Box<DmlOrderLimit>>) {
        if let Some(tail) = tail {
            let DmlOrderLimit { order_by, limit: _ } = &mut **tail;
            self.order(order_by);
        }
    }

    fn from(&mut self, from: &mut FromClause) {
        let FromClause { primary, joins } = from;
        self.table(primary);
        for join in joins {
            let FromJoin {
                kind: _,
                table,
                on,
                using_cols: _,
                natural: _,
                comma: _,
            } = join;
            self.table(table);
            self.exprs(on);
        }
    }

    /// The list an `UPDATE … FROM` or a `DELETE … USING` was written with:
    /// it is kept beside the subqueries it was lowered to, and a column
    /// written without a source's name is looked up through it.
    fn sources(&mut self, sources: &mut Option<Box<UpdateFromSources>>) {
        let Some(sources) = sources else {
            return;
        };
        let UpdateFromSources {
            from,
            sub_where,
            written,
        } = &mut **sources;
        self.from(from);
        self.exprs(sub_where);
        if let Some(written) = written {
            let WrittenDml {
                assignments,
                returning,
            } = &mut **written;
            self.assigned(assignments);
            self.items(returning.iter_mut().flatten());
        }
    }

    fn conflict(&mut self, clause: &mut OnConflictClause) {
        let OnConflictClause {
            target,
            index_where,
            constraint_name: _,
            mysql_lowered: _,
            action,
        } = clause;
        for elem in target {
            let ConflictTargetElem {
                expr,
                collation: _,
                opclass: _,
            } = elem;
            self.expr(expr);
        }
        self.exprs(index_where);
        match action {
            OnConflictAction::Nothing => {}
            OnConflictAction::Update {
                assignments,
                where_,
            } => {
                self.assigned(assignments);
                self.exprs(where_);
            }
        }
    }
}

impl Scoped for SelectStatement {
    fn walk(&mut self, w: &mut Walk<'_>) {
        let Self {
            locking: _,
            ctes,
            distinct: _,
            distinct_on,
            items,
            from,
            where_,
            where_token: _,
            group_by,
            group_by_all: _,
            having,
            having_token: _,
            unions,
            order_by,
            limit,
            offset,
            limit_with_ties: _,
            window_check_exprs,
        } = self;
        w.scoped(ctes, |w| {
            if let Some(from) = from {
                w.from(from);
            }
            w.exprs(distinct_on);
            w.items(items);
            w.exprs(where_);
            w.exprs(group_by.iter_mut().flatten());
            w.exprs(having);
            w.exprs(window_check_exprs);
            w.order(order_by);
            for count in [limit, offset].into_iter().flatten() {
                match count {
                    LimitExpr::Expr(e) => w.expr(e),
                    LimitExpr::Literal(_) | LimitExpr::Placeholder(_) => {}
                }
            }
            for (_, peer) in unions {
                peer.walk(w);
            }
        });
    }
}

impl Scoped for InsertStatement {
    fn walk(&mut self, w: &mut Walk<'_>) {
        let Self {
            ctes,
            table: _,
            table_qualified: _,
            alias: _,
            columns: _,
            rows,
            select_source,
            on_conflict,
            returning,
            overriding: _,
            mysql_ignore: _,
        } = self;
        w.scoped(ctes, |w| {
            w.exprs(rows.iter_mut().flatten());
            if let Some(source) = select_source {
                source.walk(w);
            }
            if let Some(clause) = on_conflict {
                w.conflict(clause);
            }
            w.items(returning.iter_mut().flatten());
        });
    }
}

impl Scoped for UpdateStatement {
    fn walk(&mut self, w: &mut Walk<'_>) {
        let Self {
            ctes,
            table: _,
            table_qualified: _,
            only: _,
            alias: _,
            assignments,
            from_sources,
            where_,
            order_limit,
            returning,
            mysql_ignore: _,
        } = self;
        w.scoped(ctes, |w| {
            w.assigned(assignments);
            w.sources(from_sources);
            w.exprs(where_);
            w.order_limit(order_limit);
            w.items(returning.iter_mut().flatten());
        });
    }
}

impl Scoped for DeleteStatement {
    fn walk(&mut self, w: &mut Walk<'_>) {
        let Self {
            ctes,
            table: _,
            table_qualified: _,
            only: _,
            alias: _,
            where_,
            order_limit,
            returning,
            using,
            mysql_ignore: _,
        } = self;
        w.scoped(ctes, |w| {
            w.exprs(where_);
            w.order_limit(order_limit);
            w.items(returning.iter_mut().flatten());
            w.sources(using);
        });
    }
}

impl Scoped for MergeStatement {
    fn walk(&mut self, w: &mut Walk<'_>) {
        let Self {
            ctes,
            target: _,
            target_alias: _,
            source,
            source_alias,
            source_select,
            source_column_aliases: _,
            on,
            clauses,
            returning,
        } = self;
        w.scoped(ctes, |w| {
            match source_select {
                Some(query) => query.walk(w),
                None => {
                    let meant = w.meant(source);
                    (w.visit)(Relation::MergeSource(source, source_alias), meant, &w.bound);
                }
            }
            w.expr(on);
            for clause in clauses {
                let MergeWhenClause {
                    matched: _,
                    condition,
                    action,
                } = clause;
                w.exprs(condition);
                match action {
                    MergeAction::Insert {
                        columns: _,
                        overriding: _,
                        values,
                    } => w.exprs(values),
                    MergeAction::Update { assignments } => w.assigned(assignments),
                    MergeAction::Delete | MergeAction::DoNothing => {}
                }
            }
            w.items(returning.iter_mut().flatten());
        });
    }
}

impl Scoped for CteBody {
    fn walk(&mut self, w: &mut Walk<'_>) {
        match self {
            Self::Select(s) => s.walk(w),
            Self::Insert(s) => s.walk(w),
            Self::Update(s) => s.walk(w),
            Self::Delete(s) => s.walk(w),
            Self::Merge(s) => s.walk(w),
        }
    }
}

#[cfg(test)]
mod tests;
