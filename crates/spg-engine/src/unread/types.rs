//! What PostgreSQL 18.6's analysis refuses in a query inside another one,
//! though nothing reads what it computes: a constant its operand's type
//! cannot read, an operator its operand types have not. `SELECT count(*)
//! FROM (SELECT a + 'x' FROM t) s` is `invalid input syntax for type
//! integer`, over no rows too, where an output dropped unread was never
//! computed.

use alloc::rc::Rc;
use alloc::vec::Vec;

use spg_sql::ast::{Cte, CteBody, Expr, SelectStatement, Statement, UpdateFromSources};
use spg_storage::ColumnSchema;

use crate::{Engine, EngineError};

pub(crate) mod outer_checked;
mod scope;
mod set_columns;
use scope::{plain, tables};

type Refused = Result<(), EngineError>;

/// The queries a level can name in its FROM, nearest first.
type Ctes<'a> = Vec<&'a Cte>;

/// A query, and what it can name further out.
struct Level<'a> {
    s: &'a SelectStatement,
    outer: Rc<[ColumnSchema]>,
    ctes: Ctes<'a>,
    /// another check reads its own expressions
    checked: bool,
}

impl<'a> Level<'a> {
    fn of(s: &'a SelectStatement, checked: bool) -> Self {
        Self {
            s,
            outer: Rc::default(),
            ctes: Vec::new(),
            checked,
        }
    }

    /// The WITH queries its FROM can name, its own first.
    fn named(&self) -> Ctes<'a> {
        self.s
            .ctes
            .iter()
            .chain(self.ctes.iter().copied())
            .collect()
    }
}

fn has_query(e: &Expr) -> bool {
    e.for_each_subquery(&mut |_| Err(())).is_err()
}

/// The bodies of `ctes`, where `outer` are in reach too.
fn with_queries<'a>(ctes: &'a [Cte], outer: &[&'a Cte], found: &mut Vec<Level<'a>>) {
    for (i, c) in ctes.iter().enumerate() {
        // a view's body was analysed when it was made
        if let (CteBody::Select(q), None) = (&c.body, &c.view) {
            // WITH RECURSIVE lets a body name a query written after it
            let own = if c.recursive { ctes } else { &ctes[..i] }.iter();
            found.push(Level {
                ctes: own.chain(outer.iter().copied()).collect(),
                ..Level::of(q, false)
            });
        }
    }
}

fn subqueries<'a>(
    e: &'a Expr,
    cols: &Rc<[ColumnSchema]>,
    ctes: &Ctes<'a>,
    found: &mut Vec<Level<'a>>,
) {
    let Ok(()) = e.for_each_subquery::<core::convert::Infallible>(&mut |q| {
        found.push(Level {
            s: q,
            outer: Rc::clone(cols),
            ctes: ctes.clone(),
            checked: false,
        });
        Ok(())
    });
}

impl Engine {
    /// Drop what nothing in `stmt` reads, once its types are good: one they
    /// refuse is left as written, and refused when it runs.
    pub(crate) fn drop_unread(&self, stmt: &mut Statement) {
        if self.refuse_nested_types(stmt).is_ok() {
            super::simplify(self.active_catalog(), stmt, self.sess().speaks_mysql);
        }
    }

    /// Refuse each query inside `stmt` for what its types refuse. MySQL
    /// reads such a constant by its leading number.
    /// Any other statement runs its SELECT through the same checks.
    pub(crate) fn refuse_nested_types(&self, stmt: &Statement) -> Refused {
        // a statement the log replays committed under a build that ran it
        if self.sess().speaks_mysql || crate::replay_mode::active() || outer_checked::active() {
            return Ok(());
        }
        let over = |ctes: &[Cte], table: &str, qualified, alias: Option<&str>, es: &[&Expr]| {
            self.nested_in_writer(ctes, (table, qualified, alias), es)
        };
        match stmt {
            Statement::Select(s) => self.refuse_nested_selects(s),
            Statement::Explain(e) => self.refuse_nested_types(&e.inner),
            Statement::Update(u) => {
                self.sources(u.from_sources.as_deref(), &u.ctes)?;
                let es: Vec<&Expr> = (u.assignments.iter().map(|(_, e)| e))
                    .chain(&u.where_)
                    .collect();
                over(
                    &u.ctes,
                    &u.table,
                    u.table_qualified,
                    u.alias.as_deref(),
                    &es,
                )
            }
            Statement::Delete(d) => {
                self.sources(d.using.as_deref(), &d.ctes)?;
                let es: Vec<&Expr> = d.where_.iter().collect();
                over(
                    &d.ctes,
                    &d.table,
                    d.table_qualified,
                    d.alias.as_deref(),
                    &es,
                )
            }
            _ => Ok(()),
        }
    }

    /// The same for a SELECT, whose own level the checks before a scan read.
    pub(crate) fn refuse_nested_selects(&self, s: &SelectStatement) -> Refused {
        let nested = !s.ctes.is_empty()
            || !s.unions.is_empty()
            || tables(s).any(|t| t.lateral_subquery.is_some())
            || (crate::uncorrelated::own_exprs(s).into_iter()).any(has_query);
        let substituted = outer_checked::active();
        if !nested || self.sess().speaks_mysql || crate::replay_mode::active() || substituted {
            return Ok(());
        }
        self.levels(Vec::from([Level::of(s, true)]))
    }

    /// The queries an UPDATE's FROM or a DELETE's USING lists, as written.
    fn sources(&self, from: Option<&UpdateFromSources>, ctes: &[Cte]) -> Refused {
        let read = SelectStatement {
            from: from.map(|f| f.from.clone()),
            ..SelectStatement::default()
        };
        if tables(&read).all(|t| t.lateral_subquery.is_none()) {
            return Ok(());
        }
        self.levels(Vec::from([Level {
            ctes: ctes.iter().collect(),
            ..Level::of(&read, true)
        }]))
    }

    fn nested_in_writer(
        &self,
        ctes: &[Cte],
        (table, qualified, alias): (&str, bool, Option<&str>),
        exprs: &[&Expr],
    ) -> Refused {
        if ctes.is_empty() && !exprs.iter().any(|e| has_query(e)) {
            return Ok(());
        }
        let mut found = Vec::new();
        with_queries(ctes, &[], &mut found);
        if let Some(t) = self.active_catalog().get_written(table, qualified) {
            let q = alias.unwrap_or_else(|| spg_sql::namespace::bare_of(table));
            let own = &t.schema().columns;
            let copies = own.iter().map(|c| ColumnSchema {
                name: alloc::format!("{q}.{}", c.name),
                ..c.clone()
            });
            let cols: Rc<[ColumnSchema]> = copies.chain(own.iter().cloned()).collect();
            let named: Ctes = ctes.iter().collect();
            for e in exprs {
                subqueries(e, &cols, &named, &mut found);
            }
        }
        self.levels(found)
    }

    /// Each of `first` and every query inside it, the innermost first. A
    /// list rather than a recursion: a statement nests as deep as it likes.
    fn levels(&self, first: Vec<Level<'_>>) -> Refused {
        let mut waiting = first;
        let mut found = Vec::new();
        while let Some(level) = waiting.pop() {
            let cols = self.inside(&level, &mut waiting);
            found.push((level, cols));
        }
        (found.iter().rev())
            .filter(|(level, _)| !level.checked)
            .try_for_each(|(level, cols)| self.own_level(level, cols.as_deref()))
    }

    /// Add the queries `level` reads to `waiting`, and give the columns its
    /// own expressions read, where each has a certain type.
    fn inside<'a>(
        &self,
        level: &Level<'a>,
        waiting: &mut Vec<Level<'a>>,
    ) -> Option<Rc<[ColumnSchema]>> {
        let s = level.s;
        with_queries(&s.ctes, &level.ctes, waiting);
        let ctes = level.named();
        for (i, t) in tables(s).enumerate() {
            let Some(q) = t.lateral_subquery.as_deref() else {
                continue;
            };
            // what a LATERAL one reads: the items before it, then further out
            let outer = self.scope(tables(s).take(i), &level.outer, &ctes);
            waiting.push(Level {
                s: q,
                outer: outer.unwrap_or_default(),
                ctes: ctes.clone(),
                checked: false,
            });
        }
        let cols = self.scope(tables(s), &level.outer, &ctes);
        let read = cols.clone().unwrap_or_default();
        for e in crate::uncorrelated::own_exprs(s) {
            subqueries(e, &read, &ctes, waiting);
        }
        waiting.extend(s.unions.iter().map(|(_, b)| Level {
            s: b,
            outer: Rc::clone(&level.outer),
            ctes: ctes.clone(),
            checked: level.checked,
        }));
        cols
    }

    fn own_level(&self, level: &Level<'_>, cols: Option<&[ColumnSchema]>) -> Refused {
        let (s, cat) = (level.s, self.active_catalog());
        // with a column of no certain type, only the constants it casts
        self.check_literals(s, cols.unwrap_or_default())?;
        if let Some(cols) = cols {
            crate::operand_types::check_level(s, cols, cat, false, false).map_err(|refusal| {
                let with = level.ctes.iter().copied();
                self.refused_first(s, (cols, false), cat, with, refusal)
            })?;
        }
        if s.unions.is_empty() {
            return Ok(());
        }
        let ctes = level.named();
        let peers = (s.unions.iter()).map(|(k, b)| {
            let cols = self.scope(tables(b), &level.outer, &ctes);
            (*k, set_columns::outputs(b, cols.as_deref(), cat))
        });
        let peers: Vec<_> = peers.collect();
        set_columns::check(&set_columns::outputs(s, cols, cat), &peers, cat)
    }
}
