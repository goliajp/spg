//! Collations assigned before a statement runs, refusing what PostgreSQL
//! refuses at parse time: two different explicit collations meeting
//! anywhere, and two different implicit ones meeting in something that is
//! sorted, grouped or matched (an ORDER BY, GROUP BY or DISTINCT key, a
//! window's keys, a set operation's column). A subquery's or a CTE's
//! output column that two implicit ones met in has none, and sorting or
//! grouping by it is refused too. A comparison over two different
//! implicit ones is refused only when it runs, by the evaluator.

pub(crate) mod dml_types;
mod expr;
pub(crate) mod mysql_row_operand;
mod scope;

use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{
    CteBody, Expr, LimitExpr, Literal, MergeAction, SelectItem, SelectStatement, SrcToken,
    Statement, UnionKind,
};

pub(crate) use self::expr::implicit_mismatch;
use self::expr::{Derived, merge};
use self::scope::{Output, Scope};
use crate::{Engine, EngineError};

struct Walk<'a> {
    engine: &'a Engine,
    /// In a view's stored body, whose names resolve as when it was stored.
    stored: bool,
}

/// Refuse `stmt` where PostgreSQL's collation assignment would; MySQL
/// mixes collations by rules of its own.
pub(crate) fn check_statement(engine: &Engine, stmt: &Statement) -> Result<(), EngineError> {
    if engine.sess().speaks_mysql {
        return mysql_row_operand::check_write(stmt);
    }
    // a release before 9.2.0 assigned none before a row was read
    if crate::replay_mode::older_release() {
        return Ok(());
    }
    dml_types::refused_first(engine, stmt)?;
    let w = Walk {
        engine,
        stored: false,
    };
    let none = &Scope::EMPTY;
    match stmt {
        Statement::Select(s) => w.select(s, none).map(drop),
        Statement::Insert(i) => {
            w.ctes(&i.ctes, none)?;
            let sc = Scope::table(engine, &i.table, i.alias.as_deref());
            for row in &i.rows {
                w.each(row.iter(), &sc)?;
            }
            if let Some(s) = &i.select_source {
                w.select(s, none)?;
            }
            w.items(i.returning.as_deref().unwrap_or_default(), &sc)
                .map(drop)
        }
        Statement::Update(u) => {
            w.ctes(&u.ctes, none)?;
            let sc = Scope::table(engine, &u.table, u.alias.as_deref());
            w.each(u.assignments.iter().map(|(_, e)| e), &sc)?;
            w.each(u.where_.iter(), &sc)?;
            w.items(u.returning.as_deref().unwrap_or_default(), &sc)
                .map(drop)
        }
        Statement::Delete(d) => {
            w.ctes(&d.ctes, none)?;
            let sc = Scope::table(engine, &d.table, d.alias.as_deref());
            w.each(d.where_.iter(), &sc)?;
            w.items(d.returning.as_deref().unwrap_or_default(), &sc)
                .map(drop)
        }
        Statement::Merge(m) => {
            let ctes = w.ctes(&m.ctes, none)?;
            let source = m.source_select.as_ref().map(|s| w.select(s, none));
            let sc = Scope::merge(engine, m, ctes, source.transpose()?);
            w.expr(&m.on, &sc)?;
            for c in &m.clauses {
                w.each(c.condition.iter(), &sc)?;
                match &c.action {
                    MergeAction::Insert { values, .. } => w.each(values.iter(), &sc)?,
                    MergeAction::Update { assignments } => {
                        w.each(assignments.iter().map(|(_, e)| e), &sc)?;
                    }
                    MergeAction::Delete | MergeAction::DoNothing => {}
                }
            }
            w.items(m.returning.as_deref().unwrap_or_default(), &sc)
                .map(drop)
        }
        // CREATE TABLE AS and CREATE MATERIALIZED VIEW
        Statement::CreateMaterializedView(v) => w.select(&v.body, none).map(drop),
        Statement::Explain(x) => check_statement(engine, &x.inner),
        Statement::Prepare { body, .. } => check_statement(engine, body),
        Statement::CreateView(v) => {
            let cols = w.select(&v.body, none)?;
            for (k, (name, d)) in cols.into_iter().enumerate() {
                if d.is_conflict() {
                    let name = v.columns.get(k).cloned().unwrap_or(name);
                    return Err(indeterminate(&alloc::format!("view column \"{name}\"")));
                }
            }
            Ok(())
        }
        Statement::CreateIndex(ix) => {
            let sc = Scope::table(engine, &ix.table, None);
            let keys = core::iter::once((&ix.expression, &ix.key_collation))
                .chain(ix.extra_expressions.iter().zip(&ix.extra_collations));
            for (e, collation) in keys {
                if let Some(e) = e
                    && w.expr(e, &sc)?.is_conflict()
                    && collation.is_none()
                {
                    return Err(indeterminate("index expression"));
                }
            }
            w.each(ix.partial_predicate.iter(), &sc)
        }
        Statement::CreateTable(t) => {
            w.each(
                t.columns
                    .iter()
                    .flat_map(|c| c.check.iter().chain(c.default.iter())),
                none,
            )?;
            w.each(
                t.table_constraints.iter().filter_map(|c| match c {
                    spg_sql::ast::TableConstraint::Check { expr, .. } => Some(expr),
                    _ => None,
                }),
                none,
            )
        }
        _ => Ok(()),
    }
}

/// Collation checks before a SELECT reads rows.
pub(crate) fn check_select(engine: &Engine, s: &SelectStatement) -> Result<(), EngineError> {
    if engine.sess().speaks_mysql {
        mysql_row_operand::check(s)?;
        return crate::eval::check_mysql_regexp_collations(engine, s);
    }
    let w = Walk {
        engine,
        stored: false,
    };
    w.select(s, &Scope::EMPTY).map(drop)
}

pub(super) fn indeterminate(what: &str) -> EngineError {
    EngineError::Hinted {
        hint: String::from("HINT:  Use the COLLATE clause to set the collation explicitly."),
        inner: Box::new(EngineError::Raised {
            sqlstate: "42P22".into(),
            message: alloc::format!("could not determine which collation to use for {what}"),
        }),
    }
}

impl Walk<'_> {
    fn resolve(&self, name: &str, token: SrcToken) -> Result<String, EngineError> {
        self.engine
            .resolve_clause_collation_in(name, token, self.stored)
    }

    fn items(&self, items: &[SelectItem], sc: &Scope<'_>) -> Result<Vec<Derived>, EngineError> {
        items
            .iter()
            .map(|i| match i {
                SelectItem::Expr { expr, .. } => self.expr(expr, sc),
                _ => Ok(Derived::None),
            })
            .collect()
    }

    fn ctes(
        &self,
        ctes: &[spg_sql::ast::Cte],
        sc: &Scope<'_>,
    ) -> Result<Vec<(String, Output)>, EngineError> {
        let mut out = Vec::new();
        for c in ctes {
            if let CteBody::Select(s) = &c.body {
                let stored = Walk {
                    engine: self.engine,
                    stored: self.stored
                        || (c.view.as_deref()).is_some_and(|v| {
                            crate::select::older_view(self.engine.active_catalog(), v)
                        }),
                };
                let mut cols = stored.select(s, sc)?;
                for (col, name) in cols.iter_mut().zip(&c.column_overrides) {
                    col.0.clone_from(name);
                }
                out.push((c.name.clone(), cols));
            }
        }
        Ok(out)
    }

    /// A key that may name an output column: by position, by its alias, or
    /// by being the same expression; the output column is then where PG
    /// reports a conflict.
    fn output_key(
        &self,
        key: &Expr,
        items: &[SelectItem],
        cols: &[Derived],
        sc: &Scope<'_>,
        hashed: bool,
    ) -> Result<(), EngineError> {
        let at = match key {
            Expr::Literal(Literal::Integer(n)) => {
                usize::try_from(*n).ok().and_then(|n| n.checked_sub(1))
            }
            Expr::Column(c) if c.qualifier.is_none() => items
                .iter()
                .position(|i| matches!(i, SelectItem::Expr { alias: Some(a), .. } if *a == c.name)),
            _ => None,
        }
        .or_else(|| {
            items
                .iter()
                .position(|i| matches!(i, SelectItem::Expr { expr, .. } if expr == key))
        });
        match at.and_then(|k| cols.get(k)) {
            Some(d) => d.check_key(hashed),
            None => self.expr(key, sc)?.check_key(hashed),
        }
    }

    /// Checks `s` and answers its output columns.
    fn select(&self, s: &SelectStatement, parent: &Scope<'_>) -> Result<Output, EngineError> {
        let ctes = self.ctes(&s.ctes, parent)?;
        let mut queries = Vec::new();
        let tables = s
            .from
            .iter()
            .flat_map(|f| core::iter::once(&f.primary).chain(f.joins.iter().map(|j| &j.table)));
        for t in tables {
            if let Some(sub) = &t.lateral_subquery {
                queries.push((
                    t.alias.clone().unwrap_or_default(),
                    self.select(sub, parent)?,
                ));
            }
        }
        let sc = Scope::of(self.engine, ctes, s.from.as_ref(), queries, parent);
        if let Some(f) = &s.from {
            self.each(f.joins.iter().filter_map(|j| j.on.as_ref()), &sc)?;
        }
        let mut cols = self.items(&s.items, &sc)?;
        self.each(s.where_.iter().chain(s.having.iter()), &sc)?;
        for g in s.group_by.iter().flatten() {
            self.output_key(g, &s.items, &cols, &sc, true)?;
        }
        for k in &s.distinct_on {
            self.output_key(k, &s.items, &cols, &sc, false)?;
        }
        if s.distinct {
            for d in &cols {
                d.check_key(true)?;
            }
        }
        for (kind, branch) in &s.unions {
            let theirs = self.select(branch, parent)?;
            for (mine, (_, theirs)) in cols.iter_mut().zip(theirs) {
                *mine = merge(core::mem::replace(mine, Derived::None), theirs)?;
                if mine.is_conflict() {
                    if !matches!(kind, UnionKind::All) {
                        mine.check_key(true)?;
                    }
                    *mine = Derived::Indeterminate;
                }
            }
        }
        for o in &s.order_by {
            match &o.collation {
                None => self.output_key(&o.expr, &s.items, &cols, &sc, false)?,
                Some(name) => {
                    self.resolve(name, SrcToken::NONE)?;
                }
            }
        }
        let limits = [&s.limit, &s.offset].into_iter().flatten();
        self.each(
            limits.filter_map(|l| match l {
                LimitExpr::Expr(e) => Some(&**e),
                _ => None,
            }),
            &sc,
        )?;
        let names = s.items.iter().map(|i| match i {
            SelectItem::Expr { alias: Some(a), .. } => a.clone(),
            SelectItem::Expr {
                expr: Expr::Column(c),
                ..
            } => c.name.clone(),
            SelectItem::Expr { expr, .. } => crate::describe::pg_select_item_name(expr, &[]),
            _ => String::new(),
        });
        Ok(names.zip(cols).collect())
    }
}
