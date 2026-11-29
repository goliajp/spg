//! `EXCLUDED.col` in an upsert's SET and WHERE: the value of the incoming
//! row the conflict turned away.

use alloc::boxed::Box;

use spg_sql::ast::{ColumnName, Expr};
use spg_storage::{ColumnSchema, Value};

use crate::value_to_literal_expr;

/// The incoming row, read by column name; MySQL names a column without
/// regard to case.
pub(super) struct Excluded<'a> {
    pub(super) cols: &'a [ColumnSchema],
    pub(super) incoming: &'a [Value<'static>],
    pub(super) mysql: bool,
}

impl Excluded<'_> {
    fn position(&self, name: &str) -> Option<usize> {
        (self.cols.iter().position(|c| c.name == name)).or_else(|| {
            self.mysql.then(|| {
                self.cols
                    .iter()
                    .position(|c| c.name.eq_ignore_ascii_case(name))
            })?
        })
    }

    fn boxed(&self, e: Expr) -> Box<Expr> {
        Box::new(self.sub(e))
    }

    /// v7.9.9 — `e` with every `EXCLUDED.col` replaced by a literal of the
    /// incoming row's value.
    pub(super) fn sub(&self, e: Expr) -> Expr {
        match e {
            Expr::Column(ColumnName {
                qualifier, name, ..
            }) if qualifier
                .as_deref()
                .is_some_and(|q| q.eq_ignore_ascii_case("excluded")) =>
            {
                match self.position(&name) {
                    Some(p) => {
                        let v = self.incoming.get(p).cloned().unwrap_or(Value::Null);
                        value_to_literal_expr(v)
                            .unwrap_or_else(|_| Expr::Literal(spg_sql::ast::Literal::Null))
                    }
                    None => Expr::Column(ColumnName {
                        token: spg_sql::ast::SrcToken::NONE,
                        qualifier,
                        name,
                    }),
                }
            }
            Expr::Binary { op, lhs, rhs } => Expr::Binary {
                op,
                lhs: self.boxed(*lhs),
                rhs: self.boxed(*rhs),
            },
            Expr::Unary { op, expr } => Expr::Unary {
                op,
                expr: self.boxed(*expr),
            },
            Expr::FunctionCall {
                name, args, syntax, ..
            } => Expr::FunctionCall {
                syntax,
                name,
                args: args.into_iter().map(|a| self.sub(a)).collect(),
            },
            // v7.33 (mailrs 7.32.1) — EXCLUDED refs nested inside these
            // value-expression shapes were silently passed through unsubstituted
            // by the old `other => other`, so `display_name = CASE WHEN
            // EXCLUDED.x != '' THEN EXCLUDED.x ELSE … END` reached row eval as a
            // live `excluded.` qualifier and errored. Recurse into every
            // sub-expression an upsert SET RHS can carry.
            Expr::Cast { expr, target } => Expr::Cast {
                expr: self.boxed(*expr),
                target,
            },
            Expr::IsNull { expr, negated } => Expr::IsNull {
                expr: self.boxed(*expr),
                negated,
            },
            Expr::Like {
                expr,
                pattern,
                negated,
                case_insensitive,
            } => Expr::Like {
                expr: self.boxed(*expr),
                pattern: self.boxed(*pattern),
                negated,
                case_insensitive,
            },
            Expr::InList {
                expr,
                list,
                negated,
            } => Expr::InList {
                expr: self.boxed(*expr),
                list: list.into_iter().map(|e| self.sub(e)).collect(),
                negated,
            },
            Expr::Case {
                operand,
                branches,
                else_branch,
            } => Expr::Case {
                operand: operand.map(|o| self.boxed(*o)),
                branches: branches
                    .into_iter()
                    .map(|(w, t)| (self.sub(w), self.sub(t)))
                    .collect(),
                else_branch: else_branch.map(|e| self.boxed(*e)),
            },
            // Leaves (Literal / Placeholder / non-excluded Column) and subquery-bearing nodes (a
            // separate scope where `excluded` does not apply) pass through unchanged.
            other => other,
        }
    }
}
