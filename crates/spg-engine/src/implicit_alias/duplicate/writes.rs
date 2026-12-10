//! The writes: a target is analysed before the rest of its statement,
//! after the WITH queries, and an UPDATE's or DELETE's target is an item
//! of its FROM or USING level.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{
    DeleteStatement, Expr, InsertStatement, MergeAction, MergeStatement, OnConflictAction,
    SelectItem, SrcToken, UpdateFromSources, UpdateStatement,
};
use spg_sql::namespace::is_qualified;
use spg_storage::shown_relname;

use super::super::written;
use super::{Found, Item, Walk};

impl Walk<'_> {
    /// A target written `name`, noted when it does not exist.
    fn target_named(&mut self, name: &str) {
        let cte = !is_qualified(name) && self.scopes.ctes.iter().any(|c| c == name);
        if !cte {
            self.note_missing(name, SrcToken::NONE);
        }
    }

    /// The target of an UPDATE or a DELETE, an item of its level.
    fn target(table: &str, qualified: bool, alias: Option<&String>) -> Item {
        match alias {
            Some(a) => Item {
                name: a.clone(),
                relation: None,
            },
            None => Item {
                name: String::from(shown_relname(table)),
                relation: Some(written(table, qualified)),
            },
        }
    }

    fn returning(&mut self, r: Option<&Vec<SelectItem>>) -> Found {
        self.exprs(r.into_iter().flatten().filter_map(|i| match i {
            SelectItem::Expr { expr, .. } => Some(expr),
            _ => None,
        }))
    }

    pub(super) fn insert(&mut self, i: &InsertStatement) -> Found {
        self.with_ctes(&i.ctes, |w| {
            w.target_named(&i.table);
            if let Some(src) = &i.select_source {
                w.select(src)?;
            }
            w.exprs(i.rows.iter().flatten())?;
            if let Some(oc) = &i.on_conflict
                && let OnConflictAction::Update {
                    assignments,
                    where_,
                } = &oc.action
            {
                w.exprs(assignments.iter().map(|(_, e)| e).chain(where_))?;
            }
            w.returning(i.returning.as_ref())
        })
    }

    /// FROM, WHERE, RETURNING, then SET, as PostgreSQL analyses them.
    pub(super) fn update(&mut self, u: &UpdateStatement) -> Found {
        self.with_ctes(&u.ctes, |w| {
            w.target_named(&u.table);
            let target = Self::target(&u.table, u.table_qualified, u.alias.as_ref());
            w.sources(target, u.from_sources.as_deref())?;
            w.exprs(&u.where_)?;
            w.returning(u.returning.as_ref())?;
            w.exprs(u.assignments.iter().map(|(_, e)| e))
        })
    }

    pub(super) fn delete(&mut self, d: &DeleteStatement) -> Found {
        self.with_ctes(&d.ctes, |w| {
            w.target_named(&d.table);
            let target = Self::target(&d.table, d.table_qualified, d.alias.as_ref());
            w.sources(target, d.using.as_deref())?;
            w.exprs(&d.where_)?;
            w.returning(d.returning.as_ref())
        })
    }

    /// The level of a DML target and its FROM or USING items.
    fn sources(&mut self, target: Item, from: Option<&UpdateFromSources>) -> Found {
        let Some(from) = from else {
            return Ok(());
        };
        let mut level = alloc::vec![target];
        self.from(&from.from, &mut level)?;
        self.exprs(&from.sub_where)
    }

    /// A MERGE's own two names are refused where it runs; its target, its
    /// source and their queries are read here.
    pub(super) fn merge(&mut self, m: &MergeStatement) -> Found {
        self.with_ctes(&m.ctes, |w| {
            w.target_named(&m.target);
            match &m.source_select {
                Some(src) => w.select(src)?,
                None => w.target_named(&m.source),
            }
            let mut exprs: Vec<&Expr> = alloc::vec![&m.on];
            for clause in &m.clauses {
                exprs.extend(&clause.condition);
                match &clause.action {
                    MergeAction::Insert { values, .. } => exprs.extend(values),
                    MergeAction::Update { assignments } => {
                        exprs.extend(assignments.iter().map(|(_, e)| e));
                    }
                    MergeAction::Delete | MergeAction::DoNothing => {}
                }
            }
            w.exprs(exprs)?;
            w.returning(m.returning.as_ref())
        })
    }
}
