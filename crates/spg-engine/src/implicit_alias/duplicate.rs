//! Two FROM items of one level reached by one name, which PostgreSQL 18.6
//! refuses as `table name "t" specified more than once` (42712) before it
//! resolves any column: the name is the alias, a function's name, a WITH
//! query's, or the bare name of an unaliased relation. Two unaliased
//! relations of one bare name that are different relations (`FROM t, s2.t`
//! with `t` reaching `public.t`) are read apart instead. An UPDATE's or a
//! DELETE's target is an item of its FROM or USING level.
//!
//! PostgreSQL analyses a statement's parts in order and stops at the first
//! error, so a relation that does not exist, met before the second name,
//! is refused as missing (42P01) instead. A WITH query that changes rows
//! outside the statement's own WITH list is refused in the same order.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{
    CteBody, Expr, FromClause, FromSlotRef, LimitExpr, SelectItem, SelectStatement, SrcToken,
    Statement, TableRef,
};
use spg_sql::namespace::is_qualified;
use spg_sql::parser::ParseError;
use spg_storage::Catalog;

use super::Scopes;

mod items;
mod nested_writes;
mod routines;
mod writes;

use items::made_up;
pub(crate) use nested_writes::in_text;

/// PostgreSQL's refusal of `name` given twice; it has no position.
fn refusal(name: &str) -> ParseError {
    ParseError {
        message: alloc::format!("table name \"{name}\" specified more than once"),
        token_pos: 0,
        body_pos: None,
    }
}

/// PostgreSQL's refusal of a MERGE whose target and source are reached by
/// `name`; it has no position.
fn merge_refusal(name: &str) -> ParseError {
    ParseError {
        message: alloc::format!(
            "name \"{name}\" specified more than once\nDETAIL:  The name is used both as MERGE \
             target table and data source."
        ),
        token_pos: 0,
        body_pos: None,
    }
}

/// `relation "x" does not exist` at `token`; one the statement holds no
/// token for (a DML target) has none, and the wire finds it by its name.
fn missing(name: &str, token: SrcToken) -> ParseError {
    let shown = match name.strip_prefix("__spg_pg_") {
        Some(bare) => alloc::format!("pg_catalog.{bare}"),
        None => spg_sql::namespace::display_key(name),
    };
    ParseError {
        message: alloc::format!("relation \"{shown}\" does not exist"),
        token_pos: token.index().unwrap_or(usize::MAX),
        body_pos: None,
    }
}

/// Whether `message`, with its class prefix or without, is [`refusal`]'s
/// or [`merge_refusal`]'s.
pub fn is_refusal(message: &str) -> bool {
    let message = message.trim_start_matches("parse: ");
    let merge = message.starts_with("name \"")
        && message
            .ends_with("\nDETAIL:  The name is used both as MERGE target table and data source.");
    merge
        || (message.starts_with("table name \"")
            && message.ends_with("\" specified more than once"))
}

impl crate::Engine {
    /// [`refusal`] of the first name `stmt` gives two items of one level,
    /// or that of a WITH query that changes rows below the top level, or
    /// the relation met before it that does not exist. `Ok(true)` when
    /// two items of one bare name were read apart by what the search path
    /// reaches: the statement may then not be kept past a change of path.
    /// A statement a log replays committed when it first ran, and a MySQL
    /// session has its own rule for the names.
    pub(crate) fn refuse_duplicate_names(&self, stmt: &Statement) -> Result<bool, ParseError> {
        self.walk_for_duplicate_names(|w| w.statement(stmt))
    }

    /// The walk `run` does, with what it found.
    fn walk_for_duplicate_names(
        &self,
        run: impl FnOnce(&mut Walk<'_>) -> Found,
    ) -> Result<bool, ParseError> {
        if crate::replay_mode::active() {
            return Ok(false);
        }
        let cat = self.active_catalog();
        // a table is read by its name as written, a bare one only along
        // the search path, as the executor reads it; what the path reaches
        // first may be a sequence or a view in front of that table
        let resolves = |name: &str, qualified: bool| match cat.get(name) {
            Some(_) => {
                cat.get_written(name, qualified).is_some()
                    || cat.view_written(name, qualified).is_some()
                    || (!qualified && cat.path_key(name).is_some())
            }
            None => self.require_relation(cat, name, qualified).is_ok(),
        };
        let cells = (core::cell::Cell::new(false), core::cell::Cell::new(false));
        let mut walk = Walk::new(cat, &cells, &resolves);
        walk.skips_names = self.sess().speaks_mysql;
        match run(&mut walk) {
            Ok(()) => Ok(!walk.skips_names && (walk.read_apart || cells.1.get())),
            Err(name) => Err((walk.missing.take()).unwrap_or_else(|| {
                if walk.nested_write {
                    nested_writes::refusal()
                } else if walk.merge_clash {
                    merge_refusal(&name)
                } else {
                    refusal(&name)
                }
            })),
        }
    }

    /// [`Self::refuse_duplicate_names`] for `sql` parsed again, for a host
    /// running a statement it parsed under another search path.
    ///
    /// # Errors
    /// What parsing `sql` raises, or the refusal.
    pub fn refuse_duplicate_names_in(&self, sql: &str) -> Result<(), ParseError> {
        let (stmt, _) = self.parse_leaving_collations(sql, false)?;
        self.refuse_duplicate_names(&stmt).map(drop)
    }
}

/// The name an item is reached by, and the relation it is when it is an
/// unaliased relation and not a WITH query.
struct Item {
    name: String,
    relation: Option<String>,
}

/// `Err` holds the name given twice.
type Found = Result<(), String>;

struct Walk<'a> {
    scopes: Scopes<'a>,
    resolves: &'a dyn Fn(&str, bool) -> bool,
    /// The first relation met that does not exist.
    missing: Option<ParseError>,
    /// Two unaliased relations of one bare name were read as different ones.
    read_apart: bool,
    /// The name given twice is a MERGE's target and source.
    merge_clash: bool,
    /// Names are not judged: a MySQL session reads them by its own rule, and
    /// a stored rule's were judged when it was made.
    skips_names: bool,
    /// The next WITH list is the statement's own.
    own_list: bool,
    /// The refusal is of a WITH query below the top level, not of a name.
    nested_write: bool,
}

impl<'a> Walk<'a> {
    fn new(
        cat: &'a Catalog,
        cells: &'a (core::cell::Cell<bool>, core::cell::Cell<bool>),
        resolves: &'a dyn Fn(&str, bool) -> bool,
    ) -> Self {
        Walk {
            scopes: Scopes {
                levels: Vec::new(),
                cat,
                item_named: &cells.0,
                ctes: Vec::new(),
                path_bound: &cells.1,
            },
            resolves,
            missing: None,
            read_apart: false,
            merge_clash: false,
            skips_names: false,
            own_list: false,
            nested_write: false,
        }
    }
}

impl Walk<'_> {
    fn statement(&mut self, stmt: &Statement) -> Found {
        self.own_list = nested_writes::holds_a_list(stmt);
        match stmt {
            Statement::Select(s) => self.select(s),
            Statement::Insert(i) => self.insert(i),
            Statement::Update(u) => self.update(u),
            Statement::Delete(d) => self.delete(d),
            Statement::Merge(m) => self.merge(m),
            Statement::CreateMaterializedView(v) => self.select(&v.body),
            Statement::CreateView(v) => self.select(&v.body),
            Statement::Explain(e) => self.statement(&e.inner),
            Statement::DeclareCursor { query, .. } => self.statement(query),
            Statement::Prepare { body, .. } => self.statement(body),
            Statement::CopyTo { query, .. } | Statement::CopyToFile { query, .. } => {
                query.as_deref().map_or(Ok(()), |q| self.statement(q))
            }
            Statement::CreateRule(r) => {
                self.exprs(&r.when_condition)?;
                r.commands.iter().try_for_each(|c| self.rule_action(c))
            }
            Statement::CreatePolicy(p) => self.exprs(p.using.iter().chain(&p.with_check)),
            Statement::AlterPolicy(p) => self.exprs(p.using.iter().chain(&p.with_check)),
            _ => Ok(()),
        }
    }

    /// Runs `f` with `ctes` in scope, as the binding sees them.
    fn with_ctes(
        &mut self,
        ctes: &[spg_sql::ast::Cte],
        f: impl FnOnce(&mut Self) -> Found,
    ) -> Found {
        let own_list = core::mem::take(&mut self.own_list);
        let with = self.scopes.ctes.len();
        if ctes.iter().any(|c| c.recursive) {
            self.scopes.ctes.extend(ctes.iter().map(|c| c.name.clone()));
        }
        let mut found = Ok(());
        for cte in ctes {
            found = match &cte.body {
                CteBody::Select(s) => self.select(s),
                CteBody::Insert(i) => self.insert(i),
                CteBody::Update(u) => self.update(u),
                CteBody::Delete(d) => self.delete(d),
                CteBody::Merge(m) => self.merge(m),
            }
            .and_then(|()| self.write_at_top(cte, own_list));
            if found.is_err() {
                break;
            }
            if !cte.recursive {
                self.scopes.ctes.push(cte.name.clone());
            }
        }
        let found = found.and_then(|()| f(self));
        self.scopes.ctes.truncate(with);
        found
    }

    fn select(&mut self, s: &SelectStatement) -> Found {
        self.select_beside(s, Vec::new())
    }

    /// FROM, then the clauses in the order PostgreSQL analyses them; `seed`
    /// holds the items the FROM shares a level with, which a set
    /// operation's branches, levels of their own, do not see.
    fn select_beside(&mut self, s: &SelectStatement, seed: Vec<Item>) -> Found {
        let seed = if s.unions.is_empty() {
            seed
        } else {
            Vec::new()
        };
        self.with_ctes(&s.ctes, |w| {
            let mut level = seed;
            if let Some(from) = &s.from {
                w.from(from, &mut level)?;
            }
            let items = s.items.iter().filter_map(|i| match i {
                SelectItem::Expr { expr, .. } => Some(expr),
                _ => None,
            });
            let limits = s.offset.iter().chain(&s.limit).filter_map(|l| match l {
                LimitExpr::Expr(e) => Some(&**e),
                _ => None,
            });
            let order = s.order_by.iter().map(|o| &o.expr);
            // a set operation's ORDER BY, OFFSET and LIMIT come after its branches
            let (order, after) = if s.unions.is_empty() {
                (Some(order.chain(limits)), None)
            } else {
                (None, Some(order.chain(limits)))
            };
            let exprs = items
                .chain(&s.where_)
                .chain(&s.having)
                .chain(order.into_iter().flatten())
                .chain(s.group_by.iter().flatten())
                .chain(&s.distinct_on)
                .chain(&s.window_check_exprs);
            w.exprs(exprs)?;
            s.unions.iter().try_for_each(|(_, peer)| w.select(peer))?;
            w.exprs(after.into_iter().flatten())
        })
    }

    /// Adds `from`'s items to `level` left to right, each read whole (its
    /// subqueries, its arguments, a join's ON) before the next item.
    fn from(&mut self, from: &FromClause, level: &mut Vec<Item>) -> Found {
        self.level_item(&from.primary, level)?;
        for j in &from.joins {
            self.level_item(&j.table, level)?;
            self.exprs(&j.on)?;
        }
        Ok(())
    }

    fn level_item(&mut self, t: &TableRef, level: &mut Vec<Item>) -> Found {
        // an unaliased parenthesised join names its relations at this level
        if let Some(inner) =
            (t.lateral_subquery.as_deref().filter(|_| t.nested_join)).and_then(|s| s.from.as_ref())
        {
            return self.from(inner, level);
        }
        t.try_for_each_slot(&mut |slot| match slot {
            FromSlotRef::Expr(e) => self.exprs([e]),
            FromSlotRef::Select(sub) => self.select(sub),
        })?;
        if t.names_a_relation() && !self.is_cte(t) && !made_up(t) {
            self.note_missing(&t.name, t.qualified, t.token);
        }
        match self.item(t) {
            Some(item) => self.add(level, item),
            None => Ok(()),
        }
    }

    fn is_cte(&self, t: &TableRef) -> bool {
        !t.qualified && !is_qualified(&t.name) && self.scopes.ctes.contains(&t.name)
    }

    /// Remembers `name` when it is the first relation met that does not exist.
    fn note_missing(&mut self, name: &str, qualified: bool, token: SrcToken) {
        if !self.skips_names && self.missing.is_none() && !(self.resolves)(name, qualified) {
            self.missing = Some(missing(name, token));
        }
    }

    fn exprs<'e>(&mut self, exprs: impl IntoIterator<Item = &'e Expr>) -> Found {
        for e in exprs {
            e.for_each_subquery(&mut |sub| self.select(sub))?;
        }
        Ok(())
    }
}
