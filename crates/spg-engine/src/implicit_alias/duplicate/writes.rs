//! The writes: a target is analysed before the rest of its statement,
//! after the WITH queries, and an UPDATE's or DELETE's target is an item
//! of its FROM or USING level.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{
    DeleteStatement, Expr, InsertStatement, MergeAction, MergeStatement, OnConflictAction,
    SelectItem, SrcToken, Statement, UpdateFromSources, UpdateStatement,
};
use spg_sql::namespace::is_qualified;
use spg_storage::shown_relname;

use super::super::written;
use super::nested_writes::holds_a_list;
use super::{Found, Item, Walk, missing};

impl Walk<'_> {
    /// A target written `name`, noted when it does not exist. A name
    /// written in `public` (`public\0t`, or `t` written `qualified`) is
    /// keyed bare there, and only `public`'s relation of that name answers
    /// it, never a temp one or the path's.
    fn target_named(&mut self, name: &str, qualified: bool) {
        let cte = !qualified && !is_qualified(name) && self.scopes.ctes.iter().any(|c| c == name);
        if cte {
            return;
        }
        let bare = match name.strip_prefix("public\0") {
            Some(bare) => bare,
            None if qualified && !is_qualified(name) => name,
            None => return self.note_missing(name, qualified, SrcToken::NONE),
        };
        if !self.skips_names && self.missing.is_none() && !self.in_public(bare) {
            let written = alloc::format!("public\0{bare}");
            self.missing = Some(missing(&written, SrcToken::NONE));
        }
    }

    /// Whether `public` holds a relation of the bare name `bare`; a
    /// materialized view is found as the table that holds its rows.
    fn in_public(&self, bare: &str) -> bool {
        let cat = self.scopes.cat;
        cat.get_written(bare, true).is_some()
            || cat.view_written(bare, true).is_some()
            || (cat.sequences_all()).contains_key(&*cat.in_this_database(bare))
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

    /// A rule action: its top-level FROM, an INSERT's query's, an UPDATE's
    /// FROM and a DELETE's USING, is one level with the rule's `new` and
    /// `old`, whatever the rule's event.
    pub(super) fn rule_action(&mut self, stmt: &Statement) -> Found {
        self.own_list = holds_a_list(stmt);
        let seed = || {
            ["new", "old"].map(|name| Item {
                name: String::from(name),
                relation: None,
            })
        };
        match stmt {
            Statement::Select(s) => self.select_beside(s, seed().into()),
            Statement::Insert(i) => self.insert_beside(i, seed().into()),
            Statement::Update(u) => self.update_beside(u, seed().into()),
            Statement::Delete(d) => self.delete_beside(d, seed().into()),
            _ => self.statement(stmt),
        }
    }

    pub(super) fn insert(&mut self, i: &InsertStatement) -> Found {
        self.insert_beside(i, Vec::new())
    }

    /// An INSERT whose query's FROM shares a level with `seed`.
    fn insert_beside(&mut self, i: &InsertStatement, seed: Vec<Item>) -> Found {
        self.with_ctes(&i.ctes, |w| {
            w.target_named(&i.table, i.table_qualified);
            if let Some(src) = &i.select_source {
                w.select_beside(src, seed)?;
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

    pub(super) fn update(&mut self, u: &UpdateStatement) -> Found {
        self.update_beside(u, Vec::new())
    }

    /// FROM, WHERE, RETURNING, then SET, as PostgreSQL analyses them; the
    /// FROM shares a level with `seed` and the target.
    fn update_beside(&mut self, u: &UpdateStatement, seed: Vec<Item>) -> Found {
        self.with_ctes(&u.ctes, |w| {
            w.target_named(&u.table, u.table_qualified);
            let target = Self::target(&u.table, u.table_qualified, u.alias.as_ref());
            w.sources(seed, target, u.from_sources.as_deref())?;
            w.exprs(&u.where_)?;
            w.returning(u.returning.as_ref())?;
            w.exprs(u.assignments.iter().map(|(_, e)| e))
        })
    }

    pub(super) fn delete(&mut self, d: &DeleteStatement) -> Found {
        self.delete_beside(d, Vec::new())
    }

    /// A DELETE whose USING shares a level with `seed` and the target.
    fn delete_beside(&mut self, d: &DeleteStatement, seed: Vec<Item>) -> Found {
        self.with_ctes(&d.ctes, |w| {
            w.target_named(&d.table, d.table_qualified);
            let target = Self::target(&d.table, d.table_qualified, d.alias.as_ref());
            w.sources(seed, target, d.using.as_deref())?;
            w.exprs(&d.where_)?;
            w.returning(d.returning.as_ref())
        })
    }

    /// The level of a DML target and its FROM or USING items, after
    /// `seed`; the target is not checked against `seed`.
    fn sources(
        &mut self,
        seed: Vec<Item>,
        target: Item,
        from: Option<&UpdateFromSources>,
    ) -> Found {
        let Some(from) = from else {
            return Ok(());
        };
        let mut level = seed;
        level.push(target);
        self.from(&from.from, &mut level)?;
        self.exprs(&from.sub_where)
    }

    /// The target, the source and its query, then a target and a source
    /// of one name.
    pub(super) fn merge(&mut self, m: &MergeStatement) -> Found {
        self.with_ctes(&m.ctes, |w| {
            w.target_named(&m.target, false);
            match &m.source_select {
                Some(src) => w.select(src)?,
                None => w.target_named(&m.source, false),
            }
            // PostgreSQL names an unaliased subquery `unnamed_subquery`
            let source = match m.source_name() {
                "" if m.source_select.is_some() => "unnamed_subquery",
                name => name,
            };
            if m.target_name() == source {
                w.merge_clash = true;
                return Err(String::from(m.target_name()));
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
