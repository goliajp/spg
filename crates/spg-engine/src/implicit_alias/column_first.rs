//! A bare name is a column of the nearest level that has one, and a FROM
//! item's whole row only when no level has: over `nq (a, b)` and `nr (a, c)`,
//! `(select upper(b) from nr b) from nq` reads `nq.b`, as on PostgreSQL 18.6.
//! Run alone, or judged by its alias, such a subquery would read the row, so
//! the name is written with its item here.

use alloc::string::String;
use alloc::vec::Vec;
use core::cell::Cell;

use spg_sql::ast::{
    Cte, CteBody, Expr, FromItemKind, FromJoin, FromSlot, JoinKind, LimitExpr, SelectItem,
    SelectStatement, SrcToken, Statement, TableRef,
};
use spg_sql::namespace::bare_of;
use spg_storage::Catalog;

mod level;
mod renamed;
mod with_queries;
mod writes;
use level::{Item, Kind, Level, Read};

struct Binder<'a> {
    cat: &'a Catalog,
    mysql: bool,
    /// An item was renamed: what it hid is to be written now.
    again: Cell<bool>,
    /// Write a whole row so that no column of another level takes its name:
    /// in a derived table's body, which may be merged into its query, and
    /// in a statement whose items are being renamed.
    mark_rows: Cell<bool>,
    renaming: Cell<bool>,
}

/// Qualify each such name of `stmt`, once the walk has met an item's name
/// where a column could stand.
pub(super) fn bind(cat: &Catalog, mysql: bool, stmt: &mut Statement) {
    let b = Binder {
        cat,
        mysql,
        again: Cell::new(true),
        mark_rows: Cell::new(false),
        renaming: Cell::new(false),
    };
    while b.again.replace(false) {
        b.mark_rows.set(b.renaming.get());
        match stmt {
            Statement::Select(s) => b.select(s, None, &[]),
            Statement::Insert(i) => b.insert(i, None, &[]),
            Statement::Update(u) => b.update(u, None, &[]),
            Statement::Delete(d) => b.delete(d, None, &[]),
            Statement::Merge(m) => b.merge(m, None, &[]),
            Statement::CreateMaterializedView(v) => b.select(&mut v.body, None, &[]),
            _ => {}
        }
    }
}

impl Binder<'_> {
    fn item(&self, t: &TableRef, join: Option<&FromJoin>, ctes: &[Cte]) -> Item {
        let typing = crate::describe_sample::Typing::Static;
        let around: Vec<&Cte> = ctes.iter().collect();
        let columns: Option<Vec<String>> =
            crate::describe::relation_columns(t, self.cat, typing, &around, 0)
                .map(|cols| cols.into_iter().map(|c| c.name).collect());
        let with_query = !t.qualified && ctes.iter().any(|c| c.name == t.name);
        let merged = join.and_then(|j| {
            if j.natural {
                columns.clone()
            } else {
                j.using_cols.clone()
            }
        });
        let kind = match t.kind() {
            FromItemKind::Relation if with_query => Kind::Query,
            _ if self.cat.get_written(&t.name, t.qualified).is_some() => Kind::Stored,
            FromItemKind::Relation | FromItemKind::Subquery => Kind::Query,
            _ => Kind::Function,
        };
        let name = (t.alias.clone()).unwrap_or_else(|| String::from(bare_of(&t.name)));
        let qualifier = match (&t.alias, kind) {
            // a table and a view are read by their key
            (None, Kind::Stored | Kind::Query) => t.name.clone(),
            _ => name.clone(),
        };
        Item {
            qualifier,
            name,
            kind,
            columns,
            merged: merged.unwrap_or_default(),
            either: join.is_some_and(|j| !matches!(j.kind, JoinKind::Inner | JoinKind::Left)),
            fold: self.mysql,
            in_the_way: Cell::new(false),
        }
    }

    fn expr(&self, e: &mut Expr, level: &Level<'_>, ctes: &[Cte]) {
        let Ok(()) = e.for_each_node_mut::<core::convert::Infallible>(
            &mut |n| {
                let Expr::Column(c) = n else {
                    return Ok(());
                };
                if let Some(q) = &mut c.qualifier {
                    if let Some(refused) = level.out_of_sight(q) {
                        *q = refused;
                    }
                    return Ok(());
                }
                if c.token.is_whole_row() {
                    let _ = level.out_of_sight(&c.name);
                    // where it has a column of its name, the row is read by another
                    let item = level.around().find(|i| i.name == c.name);
                    if let Some(i) = item.filter(|i| i.has(&c.name)) {
                        i.in_the_way.set(true);
                    }
                    return Ok(());
                }
                let row = match level.read(c) {
                    Read::Qualified(q) => {
                        c.qualifier = Some(String::from(q));
                        false
                    }
                    Read::Refused(q) => {
                        c.qualifier = Some(q);
                        false
                    }
                    Read::Row => true,
                    Read::AsWritten => self.mark_rows.get() && level.is_row(c),
                };
                if let Some(at) = c.token.index().filter(|_| row) {
                    c.token = SrcToken::whole_row_at(at);
                }
                Ok(())
            },
            &mut |sub| {
                self.select(sub, Some(level), ctes);
                Ok(())
            },
        );
    }

    fn items(&self, list: &mut [SelectItem], level: &Level<'_>, ctes: &[Cte]) {
        for it in list {
            if let SelectItem::Expr { expr, .. } = it {
                self.expr(expr, level, ctes);
            }
        }
    }

    /// The WITH queries in scope of a statement with `list`, nearest first.
    fn with(&self, list: &mut [Cte], up: Option<&Level<'_>>, outer: &[Cte]) -> Vec<Cte> {
        let mut seen: Vec<Cte> = (list.iter().filter(|c| c.recursive))
            .map(with_queries::unknown)
            .collect();
        seen.extend_from_slice(outer);
        for cte in list {
            let named = with_queries::named(self.cat, cte, &seen);
            if cte.recursive {
                seen.insert(0, named.clone());
            }
            let ctes = &seen;
            match &mut cte.body {
                CteBody::Select(s) => self.select(s, up, ctes),
                CteBody::Insert(i) => self.insert(i, up, ctes),
                CteBody::Update(u) => self.update(u, up, ctes),
                CteBody::Delete(d) => self.delete(d, up, ctes),
                CteBody::Merge(m) => self.merge(m, up, ctes),
            }
            if !cte.recursive {
                seen.insert(0, named);
            }
        }
        seen
    }

    /// A FROM item's arguments and a LATERAL body read the items to its
    /// left; any other body only what is around the query.
    fn slots(&self, t: &mut TableRef, left: &Level<'_>, ctes: &[Cte]) {
        let lateral = t.lateral;
        let mark_rows = self.mark_rows.get();
        let Ok(()) = t.try_for_each_slot_mut::<core::convert::Infallible>(&mut |slot| {
            match slot {
                FromSlot::Expr(e) => self.expr(e, left, ctes),
                FromSlot::Select(sub) if lateral => self.select(sub, Some(left), ctes),
                FromSlot::Select(sub) => {
                    self.mark_rows.set(true);
                    self.select(sub, left.up, ctes);
                    self.mark_rows.set(mark_rows);
                }
            }
            Ok(())
        });
    }

    fn select(&self, s: &mut SelectStatement, up: Option<&Level<'_>>, outer: &[Cte]) {
        let ctes = &self.with(&mut s.ctes, up, outer);
        let mut items: Vec<Item> = Vec::new();
        if let Some(from) = &s.from {
            items.push(self.item(&from.primary, None, ctes));
            let joined = from.joins.iter();
            items.extend(joined.map(|j| self.item(&j.table, Some(j), ctes)));
        }
        let joined = up.filter(|l| l.sources.is_some() && l.sources == s.from.as_ref());
        let around = joined.map_or(up, |l| l.up);
        let level = &Level {
            target: joined.and_then(|l| l.items.first()),
            ..Level::of(&items, up)
        };
        if let Some(from) = &mut s.from {
            let refs = core::iter::once(&mut from.primary)
                .chain(from.joins.iter_mut().map(|j| &mut j.table));
            for (n, t) in refs.enumerate() {
                self.slots(t, &Level::of(&items[..n], around), ctes);
            }
            // an ON reads the items joined so far, back to the last comma
            let mut start = 0;
            for (n, j) in from.joins.iter_mut().enumerate() {
                if j.comma {
                    start = n + 1;
                }
                let joined = &Level {
                    unseen: [&items[..start], &items[n + 2..]],
                    ..Level::of(&items[start..n + 2], up)
                };
                if let Some(on) = &mut j.on {
                    self.expr(on, joined, ctes);
                }
            }
        }
        let outputs: Vec<String> = (s.items.iter())
            .filter_map(|i| match i {
                SelectItem::Expr { expr, alias } => {
                    (alias.clone()).or_else(|| spg_sql::ast::figure_column_name(expr))
                }
                _ => None,
            })
            .collect();
        self.items(&mut s.items, level, ctes);
        for e in s.window_check_exprs.iter_mut().chain(&mut s.where_) {
            self.expr(e, level, ctes);
        }
        // MySQL reads an output column in HAVING too, and inside an expression
        let level = &Level {
            outputs: if self.mysql { &outputs } else { &[] },
            ..*level
        };
        if let Some(h) = &mut s.having {
            self.expr(h, level, ctes);
        }
        // a bare name there is the output column of that name first, and in
        // GROUP BY once no item of the query has such a column
        let output = |e: &Expr| matches!(e, Expr::Column(c) if c.qualifier.is_none() && outputs.contains(&c.name));
        let own = |e: &Expr| matches!(e, Expr::Column(c) if items.iter().any(|i| i.has(&c.name)));
        let grouped = (s.group_by.iter_mut().flatten()).filter(|e| !output(e) || own(e));
        let ordered = (s.order_by.iter_mut().map(|o| &mut o.expr))
            .filter(|_| s.unions.is_empty())
            .chain(&mut s.distinct_on)
            .filter(|e| !output(e));
        for e in grouped.chain(ordered) {
            self.expr(e, level, ctes);
        }
        for l in s.limit.iter_mut().chain(&mut s.offset) {
            if let LimitExpr::Expr(e) = l {
                self.expr(e, level, ctes);
            }
        }
        for (_, peer) in &mut s.unions {
            self.select(peer, up, ctes);
        }
        for (n, i) in items.iter().enumerate().filter(|(_, i)| i.in_the_way.get()) {
            self.again.set(true);
            // once every whole row is marked, as a column may take the old name
            if self.renaming.replace(true) && self.mark_rows.get() {
                renamed::rename(s, n, &renamed::free_name(s, &i.name, level));
            }
        }
    }
}
