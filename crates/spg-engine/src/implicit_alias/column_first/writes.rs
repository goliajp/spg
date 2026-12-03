//! The levels of an INSERT, UPDATE, DELETE and MERGE.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{
    Cte, DeleteStatement, Expr, InsertStatement, MergeAction, MergeMatched, MergeStatement,
    OnConflictAction, SelectItem, SelectStatement, TableRef, UpdateFromSources, UpdateStatement,
};
use spg_sql::namespace::is_qualified;

use super::Binder;
use super::level::{Item, Kind, Level};

fn returned(list: &mut Option<Vec<SelectItem>>) -> impl Iterator<Item = &mut Expr> {
    list.iter_mut().flatten().filter_map(|i| match i {
        SelectItem::Expr { expr, .. } => Some(expr),
        _ => None,
    })
}

impl Binder<'_> {
    fn target(&self, (table, qualified): (&str, bool), alias: Option<&String>) -> Item {
        let t = TableRef {
            name: String::from(table),
            qualified,
            alias: alias.cloned(),
            ..TableRef::default()
        };
        Item {
            qualifier: alias.cloned().unwrap_or_else(|| String::from(table)),
            kind: Kind::Stored,
            ..self.item(&t, None, &[])
        }
    }

    pub(super) fn insert(&self, i: &mut InsertStatement, up: Option<&Level<'_>>, outer: &[Cte]) {
        let ctes = &self.with(&mut i.ctes, up, outer);
        if let Some(src) = &mut i.select_source {
            self.select(src, up, ctes);
        }
        for e in super::super::dml::values(&mut i.rows) {
            self.expr(e, &Level::of(&[], up), ctes);
        }
        let target = || self.target((&i.table, i.table_qualified), i.alias.as_ref());
        let excluded = Item {
            qualifier: String::from("excluded"),
            name: String::from("excluded"),
            ..target()
        };
        let items = [target(), excluded];
        if let Some(oc) = &mut i.on_conflict
            && let OnConflictAction::Update {
                assignments,
                where_,
            } = &mut oc.action
        {
            // MySQL's bare names are the target's
            let seen = if oc.mysql_lowered { 1 } else { 2 };
            for e in assignments.iter_mut().map(|(_, e)| e).chain(where_) {
                self.expr(e, &Level::of(&items[..seen], up), ctes);
            }
        }
        let returning = i.returning.as_deref_mut().unwrap_or_default();
        self.items(returning, &Level::of(&items[..1], up), ctes);
    }

    pub(super) fn update(&self, u: &mut UpdateStatement, up: Option<&Level<'_>>, outer: &[Cte]) {
        let ctes = &self.with(&mut u.ctes, up, outer);
        let target = self.target((&u.table, u.table_qualified), u.alias.as_ref());
        let set = u.assignments.iter_mut().map(|(_, e)| e);
        if let Some(src) = &mut u.from_sources {
            let read = set.chain(returned(&mut u.returning));
            self.joined(src, u.where_.as_mut(), read, target, (up, ctes));
            return;
        }
        let level = &Level::of(core::slice::from_ref(&target), up);
        for e in set.chain(&mut u.where_).chain(returned(&mut u.returning)) {
            self.expr(e, level, ctes);
        }
    }

    /// An UPDATE or DELETE of a target joined to `src`, which its parse reads
    /// in subqueries: `where_`, whose query is over `src`, sees the target
    /// alone, and `read` both. `src` stays what those subqueries read.
    fn joined<'e>(
        &self,
        src: &mut UpdateFromSources,
        where_: Option<&mut Expr>,
        read: impl Iterator<Item = &'e mut Expr>,
        target: Item,
        (up, ctes): (Option<&Level<'_>>, &[Cte]),
    ) {
        let written = src.from.clone();
        let tables =
            core::iter::once(&written.primary).chain(written.joins.iter().map(|j| &j.table));
        let mut items = alloc::vec![target];
        items.extend(tables.map(|t| self.item(t, None, ctes)));
        let both = &Level {
            sources: Some(&written),
            ..Level::of(&items, up)
        };
        let alone = &Level {
            items: &items[..1],
            ..*both
        };
        let mut join = SelectStatement {
            from: Some(written.clone()),
            where_: src.sub_where.take(),
            ..SelectStatement::default()
        };
        self.select(&mut join, Some(alone), ctes);
        src.sub_where = join.where_;
        src.from = join.from.unwrap_or_else(|| written.clone());
        if let Some(w) = where_ {
            self.expr(w, alone, ctes);
        }
        // a name of the statement's own level is resolved when it runs
        for e in read {
            let Ok(()) =
                e.for_each_node_mut::<core::convert::Infallible>(&mut |_| Ok(()), &mut |sub| {
                    self.select(sub, Some(both), ctes);
                    Ok(())
                });
        }
    }

    pub(super) fn delete(&self, d: &mut DeleteStatement, up: Option<&Level<'_>>, outer: &[Cte]) {
        let ctes = &self.with(&mut d.ctes, up, outer);
        let target = self.target((&d.table, d.table_qualified), d.alias.as_ref());
        if let Some(src) = &mut d.using {
            let read = returned(&mut d.returning);
            self.joined(src, d.where_.as_mut(), read, target, (up, ctes));
            return;
        }
        let level = &Level::of(core::slice::from_ref(&target), up);
        for e in d.where_.iter_mut().chain(returned(&mut d.returning)) {
            self.expr(e, level, ctes);
        }
    }

    /// The source of a MERGE.
    fn source(&self, m: &MergeStatement, ctes: &[Cte]) -> Item {
        let t = TableRef {
            name: m.source.clone(),
            qualified: is_qualified(&m.source),
            alias: m.source_alias.clone(),
            lateral_subquery: m.source_select.clone(),
            unnest_column_aliases: m.source_column_aliases.clone(),
            ..TableRef::default()
        };
        self.item(&t, None, ctes)
    }

    /// A WHEN clause reads only the rows it has: an INSERT the source's, one
    /// NOT MATCHED BY SOURCE the target's. Either goes by its bare name.
    pub(super) fn merge(&self, m: &mut MergeStatement, up: Option<&Level<'_>>, outer: &[Cte]) {
        let ctes = &self.with(&mut m.ctes, up, outer);
        if let Some(src) = &mut m.source_select {
            self.select(src, up, ctes);
        }
        let target = (m.target.as_str(), is_qualified(&m.target));
        let mut items = [
            self.target(target, m.target_alias.as_ref()),
            self.source(m, ctes),
        ];
        for i in &mut items {
            i.qualifier.clone_from(&i.name);
        }
        let both = &Level::of(&items, up);
        self.expr(&mut m.on, both, ctes);
        for c in &mut m.clauses {
            let (seen, rest) = match c.matched {
                MergeMatched::Matched => (&items[..], &[][..]),
                MergeMatched::NotMatched => (&items[1..], &items[..1]),
                MergeMatched::NotMatchedBySource => (&items[..1], &items[1..]),
            };
            let level = &Level {
                unseen: [rest, &[]],
                ..Level::of(seen, up)
            };
            let action: Vec<&mut Expr> = match &mut c.action {
                MergeAction::Insert { values, .. } => values.iter_mut().collect(),
                MergeAction::Update { assignments } => {
                    assignments.iter_mut().map(|(_, e)| e).collect()
                }
                MergeAction::Delete | MergeAction::DoNothing => Vec::new(),
            };
            for e in c.condition.iter_mut().chain(action) {
                self.expr(e, level, ctes);
            }
        }
        self.items(m.returning.as_deref_mut().unwrap_or_default(), both, ctes);
    }
}
