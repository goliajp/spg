//! A query of `pg_attribute` that asks for one relation's columns
//! (`WHERE attrelid = 'e'::regclass`, how psql and drivers ask) has only
//! that relation's rows built, and one of `pg_class` for one relation
//! (`WHERE c.oid = …`) only its row: building every relation's cost
//! such a query some 32 million instructions. The WHERE still runs, so the rows
//! left out are only ones it refuses, whichever side of a join the view
//! is on.

use alloc::vec::Vec;

use spg_sql::ast::{BinOp, Expr, SelectStatement};
use spg_storage::{Row, Value};

use crate::Engine;

fn conjuncts<'e>(e: &'e Expr, into: &mut Vec<&'e Expr>) {
    match e {
        Expr::Binary {
            lhs,
            op: BinOp::And,
            rhs,
        } => {
            conjuncts(lhs, into);
            conjuncts(rhs, into);
        }
        e => into.push(e),
    }
}

impl Engine {
    /// The relation oid the statement's one reference to `view` is
    /// filtered to by its `column`; `None` when there is no such filter.
    pub(crate) fn one_relation_of(
        &self,
        stmt: &SelectStatement,
        (view, column): (&str, &str),
    ) -> Option<i64> {
        // a second reference reads the same built rows, without the filter
        if alloc::format!("{stmt:?}")
            .matches(&alloc::format!("{view:?}"))
            .count()
            != 1
        {
            return None;
        }
        let from = stmt.from.as_ref()?;
        let mut items = core::iter::once(&from.primary).chain(from.joins.iter().map(|j| &j.table));
        let t = items.find(|t| t.name == view && t.lateral_subquery.is_none())?;
        let alias = t.alias.as_deref().unwrap_or(view);
        let ours = |e: &Expr| {
            matches!(e, Expr::Column(c) if c.name.eq_ignore_ascii_case(column)
                && c.qualifier.as_deref().is_none_or(|q| q.eq_ignore_ascii_case(alias)))
        };
        let mut all = Vec::new();
        conjuncts(stmt.where_.as_ref()?, &mut all);
        all.into_iter().find_map(|c| {
            let Expr::Binary {
                lhs,
                op: BinOp::Eq,
                rhs,
            } = c
            else {
                return None;
            };
            let value = match (ours(lhs), ours(rhs)) {
                (true, false) => rhs,
                (false, true) => lhs,
                _ => return None,
            };
            if !crate::eval::compiled::constant_expr(value) {
                return None;
            }
            let mut ctx =
                crate::eval::EvalContext::new(&[], None).with_catalog(self.active_catalog());
            ctx.engine = Some(self);
            match crate::eval::eval_expr(value, &Row::new(Vec::new()), &ctx).ok()? {
                Value::BigInt(n) => Some(n),
                Value::Int(n) => Some(i64::from(n)),
                Value::RegClass(n, _) => Some(n),
                Value::Text(t) => t.trim().parse().ok(),
                _ => None,
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use spg_sql::ast::Statement;

    use crate::Engine;

    fn only(e: &Engine, sql: &str) -> Option<i64> {
        let Statement::Select(s) = spg_sql::parser::parse_statement(sql).unwrap() else {
            panic!("{sql}");
        };
        e.one_relation_of(&s, ("__spg_pg_attribute", "attrelid"))
    }

    #[test]
    fn only_a_filter_on_the_one_reference_narrows_the_rows() {
        let mut e = Engine::new();
        e.execute("create table t (a int)").unwrap();
        e.execute("create table x (attrelid oid)").unwrap();
        let t = only(&e, "select oid from pg_class where false");
        assert_eq!(t, None);
        let oid = only(
            &e,
            "select attname from pg_attribute where attrelid = 't'::regclass",
        );
        assert!(oid.is_some_and(|o| o > 0), "{oid:?}");
        for sql in [
            "select attname from pg_attribute a where a.attrelid = 't'::regclass and attnum > 0",
            "select attname from pg_attribute where 't'::regclass = attrelid",
            "select a.attname from pg_class c left join pg_attribute a on a.attrelid = c.oid \
             where a.attrelid = 't'::regclass",
        ] {
            assert_eq!(only(&e, sql), oid, "{sql}");
        }
        for sql in [
            // OR, a column, another relation's column, a second reference
            "select attname from pg_attribute where attrelid = 't'::regclass or attnum = 1",
            "select attname from pg_attribute where attrelid = attnum",
            "select a.attname from pg_attribute a join pg_class c on true where c.oid = 't'::regclass",
            "select attname from pg_attribute where attrelid = 't'::regclass \
             and exists (select 1 from pg_attribute b where b.attrelid = 1)",
            "select attname from pg_attribute",
            // another relation's column of that name, a value that is not constant
            "select a.attname from pg_attribute a, x where x.attrelid = 't'::regclass",
            "select attname from pg_attribute where attrelid = (random() * 0)::int",
        ] {
            assert_eq!(only(&e, sql), None, "{sql}");
        }
    }
}
