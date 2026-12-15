use alloc::string::{String, ToString};

use spg_sql::ast::{Cte, Expr, FromSlot, SelectItem, SelectStatement, Statement, TableRef};
use spg_storage::Catalog;

use crate::column_check::scoped::ordered::OrderedScope;
use crate::eval::EvalError;
use crate::{Engine, EngineError};

mod condition;
mod ordered;

#[derive(Clone, Copy, PartialEq)]
enum Voice {
    Loud,
    Quiet,
}

impl Engine {
    pub(crate) fn mysql_read_conditions(&self, stmt: &mut Statement) -> Result<bool, EngineError> {
        if !self.sess().speaks_mysql || !super::hex_marks::candidate(stmt) {
            return Ok(false);
        }
        let described = match stmt {
            Statement::Explain(e) => &e.inner,
            _ => &*stmt,
        };
        let wants = crate::mysql_denial::Wants::of(self, described);
        let mut reader = Reader::new(self, Voice::Loud);
        let result = self
            .acl_check_statement(stmt)
            .and_then(|()| reader.statement(stmt));
        if let Err(error) = result {
            return Err(self.finish_mysql_condition_error(error, wants.as_ref()));
        }
        if reader.changed {
            crate::constfold::fold_statement(stmt, true, crate::constfold::Decided::Keep);
        }
        Ok(reader.changed)
    }

    pub(crate) fn mysql_settle_prepared_conditions(
        &self,
        stmt: &mut Statement,
    ) -> Result<bool, EngineError> {
        if !super::hex_marks::candidate(stmt) {
            return Ok(false);
        }
        settle_quietly(stmt, |settled| {
            let mut reader = Reader::new(self, Voice::Quiet);
            reader.statement(settled)?;
            Ok(reader.changed)
        })
    }
}

fn settle_quietly(
    stmt: &mut Statement,
    read: impl FnOnce(&mut Statement) -> Result<bool, EngineError>,
) -> Result<bool, EngineError> {
    let mut settled = stmt.clone();
    match read(&mut settled) {
        Ok(true) => {
            crate::constfold::fold_statement(&mut settled, true, crate::constfold::Decided::Keep);
            *stmt = settled;
            Ok(true)
        }
        Err(error @ EngineError::Eval(EvalError::StackDepthExceeded)) => Err(error),
        _ => Ok(false),
    }
}

struct Reader<'e> {
    engine: &'e Engine,
    cat: &'e Catalog,
    voice: Voice,
    changed: bool,
}

type Scope<'a, 'e> = OrderedScope<'a, 'e>;

impl<'e> Reader<'e> {
    fn new(engine: &'e Engine, voice: Voice) -> Self {
        Self {
            engine,
            cat: engine.active_catalog(),
            voice,
            changed: false,
        }
    }

    fn statement(&mut self, mut stmt: &mut Statement) -> Result<(), EngineError> {
        while let Statement::Explain(e) = stmt {
            stmt = &mut e.inner;
        }
        match stmt {
            Statement::Select(s) => self.root_select(s),
            Statement::CreateMaterializedView(m) if m.as_plain_table => {
                self.root_select(&mut m.body)
            }
            Statement::Insert(i) => {
                self.engine.validate_insert(i, self.cat)?;
                self.ctes(&mut i.ctes, None)?;
                if let Some(s) = &mut i.select_source {
                    self.select(s, None)?;
                }
                Ok(())
            }
            Statement::Update(u) => {
                let target = target(&u.table, u.alias.as_ref(), u.table_qualified);
                let from = u.from_sources.as_ref().map(|f| &f.from);
                self.engine
                    .require_relation(self.cat, &u.table, u.table_qualified)?;
                self.engine.validate_dml_predicate_relations(
                    &u.ctes,
                    from,
                    u.where_.as_ref(),
                    self.cat,
                )?;
                self.ctes(&mut u.ctes, None)?;
                let scope = Scope::new(
                    self.engine,
                    self.cat,
                    Some(&target),
                    from,
                    None,
                    !u.ctes.is_empty(),
                )?;
                if let Some(e) = &mut u.where_ {
                    self.condition(e, &scope, &[], "where clause")?;
                }
                self.engine.require_target_columns(
                    self.cat,
                    &u.table,
                    u.table_qualified,
                    u.assignments.iter().map(|(c, _)| c.as_str()),
                )?;
                for (_, e) in &mut u.assignments {
                    self.expression(e, &scope, &[], None)?;
                }
                self.items(u.returning.iter_mut().flatten(), &scope, None)
            }
            Statement::Delete(d) => {
                let target = target(&d.table, d.alias.as_ref(), d.table_qualified);
                let from = d.using.as_ref().map(|f| &f.from);
                self.engine
                    .require_relation(self.cat, &d.table, d.table_qualified)?;
                self.engine.validate_dml_predicate_relations(
                    &d.ctes,
                    from,
                    d.where_.as_ref(),
                    self.cat,
                )?;
                self.ctes(&mut d.ctes, None)?;
                let scope = Scope::new(
                    self.engine,
                    self.cat,
                    Some(&target),
                    from,
                    None,
                    !d.ctes.is_empty(),
                )?;
                if let Some(e) = &mut d.where_ {
                    self.condition(e, &scope, &[], "where clause")?;
                }
                self.items(d.returning.iter_mut().flatten(), &scope, None)
            }
            _ => Ok(()),
        }
    }

    fn root_select(&mut self, s: &mut SelectStatement) -> Result<(), EngineError> {
        self.engine.validate_from_relations(s, self.cat)?;
        self.select(s, None)
    }

    fn ctes(
        &mut self,
        ctes: &mut [Cte],
        parent: Option<&Scope<'_, 'e>>,
    ) -> Result<(), EngineError> {
        for cte in ctes {
            if let Some(body) = cte.body.as_select_mut() {
                self.select(body, parent)?;
            }
        }
        Ok(())
    }

    fn select(
        &mut self,
        s: &mut SelectStatement,
        parent: Option<&Scope<'_, 'e>>,
    ) -> Result<(), EngineError> {
        crate::stack_depth::check()?;
        let scope = Scope::new(
            self.engine,
            self.cat,
            None,
            s.from.as_ref(),
            parent,
            !s.ctes.is_empty(),
        )?;
        self.items(&mut s.items, &scope, Some("field list"))?;
        self.ctes(&mut s.ctes, parent)?;
        for (_, peer) in &mut s.unions {
            self.select(peer, parent)?;
        }
        if let Some(from) = &mut s.from {
            self.visit_from_item(&mut from.primary, &scope)?;
            for join in &mut from.joins {
                self.visit_from_item(&mut join.table, &scope)?;
            }
        }
        if let Some(e) = &mut s.where_ {
            self.condition(e, &scope, &s.items, "where clause")?;
        }
        if let Some(from) = &mut s.from {
            for (index, join) in from.joins.iter_mut().enumerate() {
                if let Some(on) = &mut join.on {
                    let prefix = scope.join_prefix(index + 2);
                    self.condition(on, &prefix, &[], "on clause")?;
                }
            }
        }
        if let Some(e) = &mut s.having {
            self.condition(e, &scope, &s.items, "having clause")?;
        }
        for e in s
            .group_by
            .iter_mut()
            .flatten()
            .chain(s.order_by.iter_mut().map(|o| &mut o.expr))
            .chain(&mut s.distinct_on)
            .chain(&mut s.window_check_exprs)
        {
            self.expression(e, &scope, &[], None)?;
        }
        for e in crate::limit_expr::open_counts_mut(s) {
            self.expression(e, &scope, &[], None)?;
        }
        Ok(())
    }

    fn items<'s>(
        &mut self,
        items: impl IntoIterator<Item = &'s mut SelectItem>,
        scope: &Scope<'_, 'e>,
        clause: Option<&str>,
    ) -> Result<(), EngineError> {
        for item in items {
            if let SelectItem::Expr { expr, .. } = item {
                self.expression(expr, scope, &[], clause)?;
            }
        }
        Ok(())
    }

    fn visit_from_item(
        &mut self,
        table: &mut TableRef,
        scope: &Scope<'_, 'e>,
    ) -> Result<(), EngineError> {
        table.try_for_each_slot_mut(&mut |slot| match slot {
            FromSlot::Expr(e) => self.expression(e, scope, &[], None),
            FromSlot::Select(s) => self.select(s, Some(scope)),
        })
    }

    fn expression(
        &mut self,
        expr: &mut Expr,
        scope: &Scope<'_, 'e>,
        items: &[SelectItem],
        clause: Option<&str>,
    ) -> Result<(), EngineError> {
        ordered::visit(expr, clause, |event| match event {
            ordered::Event::Check(column, clause) => {
                scope.check(self.engine, items, column, clause)
            }
            ordered::Event::Child(child) => self.select(child, Some(scope)),
        })
    }
}

fn target(table: &str, alias: Option<&String>, qualified: bool) -> TableRef {
    let mut target = crate::acl::bare_table_ref(table.to_string());
    target.alias = alias.cloned();
    target.qualified = qualified;
    target
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quiet_failure_discards_the_work_without_hiding_depth_errors() {
        let saved = spg_sql::parser::parse_statement("SELECT 1").unwrap();
        let replacement = spg_sql::parser::parse_statement("SELECT 2").unwrap();
        let mut stmt = saved.clone();
        let depth = settle_quietly(&mut stmt, |working| {
            *working = replacement.clone();
            Err(EvalError::StackDepthExceeded.into())
        });
        assert!(matches!(
            depth,
            Err(EngineError::Eval(EvalError::StackDepthExceeded))
        ));
        assert_eq!(stmt, saved);
        let ordinary = settle_quietly(&mut stmt, |working| {
            *working = replacement;
            Err(EngineError::Unsupported(
                "condition cannot be settled".into(),
            ))
        });
        assert!(matches!(ordinary, Ok(false)));
        assert_eq!(stmt, saved);
    }
}
