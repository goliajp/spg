//! A truth value where MySQL takes a value of any other type: it is the
//! number 1 or 0. `sum(x = 1)` counts, `(x = 1) + 1` adds, `active = 1` and
//! `x = true` compare numbers, and `concat(x = 1, 'z')` is `1z`.

use alloc::borrow::Cow;
use alloc::vec::Vec;

use spg_sql::ast::{BinOp, CastTarget, Expr, Literal, SelectItem, SelectStatement, UnOp};
use spg_storage::{ColumnSchema, DataType};

use super::Scope;
use super::hex_truths::{Place, fold};
use super::kind::wrap;

impl Scope<'_> {
    fn is_truth(&self, e: &Expr) -> bool {
        if crate::mysql_int_type::is_truth(e) {
            return true;
        }
        match e {
            Expr::Case {
                branches,
                else_branch,
                ..
            } => self.all_truths(
                branches
                    .iter()
                    .map(|(_, t)| t)
                    .chain(else_branch.as_deref()),
            ),
            Expr::FunctionCall { name, args, .. } | Expr::WindowFunction { name, args, .. } => {
                match name.to_ascii_lowercase().as_str() {
                    // a DECIMAL
                    "sum" | "avg" => false,
                    "if" => self.all_truths(args.iter().skip(1)),
                    "coalesce" | "ifnull" | "greatest" | "least" => self.all_truths(args.iter()),
                    "isnull" | "regexp_like" | "json_contains" | "json_contains_path"
                    | "json_overlaps" | "json_valid" => true,
                    _ => self.described_truth(e),
                }
            }
            _ => self.described_truth(e),
        }
    }

    fn described_truth(&self, e: &Expr) -> bool {
        crate::describe::describe_expr_type(e, self.cols) == Some(DataType::Bool)
    }

    /// Whether `es` are truth values, NULLs aside.
    fn all_truths<'e>(&self, es: impl Iterator<Item = &'e Expr>) -> bool {
        let mut es = es
            .filter(|e| !matches!(e, Expr::Literal(Literal::Null)))
            .peekable();
        es.peek().is_some() && es.all(|e| self.is_truth(e))
    }

    /// `e`, when it is a truth value, as its number.
    fn truth_number(&self, e: &mut Expr) {
        if let Expr::Literal(Literal::Bool(b)) = e {
            *e = Expr::Literal(Literal::Integer(i64::from(*b)));
        } else if self.is_truth(e) {
            wrap(e, CastTarget::Int);
        }
    }

    /// The truth values among `es` as numbers, when something else is there.
    fn mixed<'e>(&self, es: impl Iterator<Item = &'e mut Expr>) {
        let mut es: Vec<&mut Expr> = es.collect();
        let truth = |e: &&mut Expr| self.is_truth(e) || matches!(e, Expr::Literal(Literal::Null));
        if !es.iter().all(truth) {
            es.iter_mut().for_each(|e| self.truth_number(e));
        }
    }

    /// `column = 1` over a column of truth values asks whether it is true,
    /// as an index of the column answers it.
    fn asks_truth(&self, lhs: &Expr, op: BinOp, rhs: &mut Expr) -> bool {
        let Expr::Literal(Literal::Integer(n @ (0 | 1))) = rhs else {
            return false;
        };
        let asks = matches!(op, BinOp::Eq | BinOp::NotEq)
            && matches!(lhs, Expr::Column(_))
            && self.is_truth(lhs);
        if asks {
            *rhs = Expr::Literal(Literal::Bool(*n == 1));
        }
        asks
    }

    /// A UNION's column is of truth values when every SELECT of it gives
    /// one, and else of numbers.
    pub(super) fn union_truths(&self, s: &mut SelectStatement) {
        if s.unions.is_empty() {
            return;
        }
        let mut arms: Vec<(Cow<'_, [ColumnSchema]>, &mut Vec<SelectItem>)> = Vec::new();
        let cols = self.columns_of(s, self.ctes);
        arms.push((cols, &mut s.items));
        for (_, u) in &mut s.unions {
            let cols = self.columns_of(u, self.ctes);
            arms.push((cols, &mut u.items));
        }
        // the columns a star reads are not lined up here
        let star = arms.iter().any(|(cols, items)| {
            let star = |i: &SelectItem| !matches!(i, SelectItem::Expr { .. });
            items.iter().any(star) && cols.iter().all(|c| c.ty != DataType::Bool)
        });
        for at in 0.. {
            let mut column: Vec<(Scope<'_>, &mut Expr)> = Vec::new();
            for (cols, items) in &mut arms {
                if let Some(SelectItem::Expr { expr, .. }) = items.get_mut(at) {
                    column.push((Scope { cols, ..*self }, expr));
                }
            }
            if column.is_empty() {
                return;
            }
            let truth = |(here, e): &(Scope<'_>, &mut Expr)| {
                here.is_truth(e) || matches!(e, Expr::Literal(Literal::Null))
            };
            if star || !column.iter().all(truth) {
                column.iter_mut().for_each(|(here, e)| here.truth_number(e));
            }
        }
    }

    fn conditional_place<'e>(&self, branches: impl Iterator<Item = &'e Expr>) -> Place {
        if self.cond
            && branches.into_iter().all(|expr| {
                expr.for_each_node(
                    &mut |node| {
                        if matches!(node, Expr::Column(_)) {
                            Err(())
                        } else {
                            Ok(())
                        }
                    },
                    &mut |_| Err(()),
                )
                .is_ok()
            })
        {
            Place::Once
        } else {
            Place::Each
        }
    }

    pub(super) fn truths(&self, e: &mut Expr) {
        self.literals(e);
        match e {
            Expr::Binary { lhs, op, rhs } => match op {
                BinOp::And | BinOp::Or | BinOp::LogicalXor => {
                    fold(lhs, Place::Once, self.at);
                    fold(rhs, Place::Once, self.at);
                }
                _ if self.asks_truth(lhs, *op, rhs) || self.asks_truth(rhs, *op, lhs) => {}
                BinOp::Eq
                | BinOp::NotEq
                | BinOp::Lt
                | BinOp::LtEq
                | BinOp::Gt
                | BinOp::GtEq
                | BinOp::IsDistinctFrom
                | BinOp::IsNotDistinctFrom => self.mixed([&mut **lhs, &mut **rhs].into_iter()),
                _ => {
                    self.truth_number(lhs);
                    self.truth_number(rhs);
                }
            },
            Expr::Unary {
                op: UnOp::Neg | UnOp::BitNot,
                expr,
            } => self.truth_number(expr),
            Expr::Unary {
                op: UnOp::Not,
                expr,
            } => fold(expr, Place::Once, self.at),
            // IS UNKNOWN reads no truth, so a string there warns of nothing
            Expr::BoolTest {
                expr,
                value: Some(_),
                ..
            } => {
                fold(expr, Place::Once, self.at);
                self.read_column(expr);
            }
            Expr::Like { expr, pattern, .. } => {
                self.truth_number(expr);
                self.truth_number(pattern);
            }
            Expr::InList { expr, list, .. } => {
                self.mixed(core::iter::once(&mut **expr).chain(list.iter_mut()));
            }
            Expr::Case {
                operand,
                branches,
                else_branch,
            } => {
                if operand.is_none() {
                    let place = self.conditional_place(
                        branches
                            .iter()
                            .map(|(_, then)| then)
                            .chain(else_branch.as_deref()),
                    );
                    branches
                        .iter_mut()
                        .for_each(|(w, _)| fold(w, place, self.at));
                }
                if let Some(operand) = operand {
                    self.mixed(
                        core::iter::once(&mut **operand).chain(branches.iter_mut().map(|(w, _)| w)),
                    );
                }
                self.mixed((branches.iter_mut().map(|(_, t)| t)).chain(else_branch.as_deref_mut()));
                self.picked(
                    (branches.iter_mut().map(|(_, t)| t)).chain(else_branch.as_deref_mut()),
                );
            }
            Expr::Cast { expr, target }
                if !matches!(
                    target,
                    CastTarget::Json | CastTarget::Jsonb | CastTarget::Bool | CastTarget::Int
                ) =>
            {
                self.truth_number(expr);
            }
            Expr::FunctionCall { name, args, .. } | Expr::WindowFunction { name, args, .. } => {
                let name = name.to_ascii_lowercase();
                match name.as_str() {
                    "if" => {
                        let place = self.conditional_place(args.iter().skip(1));
                        if let Some(condition) = args.first_mut() {
                            fold(condition, place, self.at);
                        }
                        self.mixed(args.iter_mut().skip(1));
                        self.picked(args.iter_mut().skip(1));
                    }
                    "coalesce" | "ifnull" | "greatest" | "least" => {
                        self.mixed(args.iter_mut());
                        self.picked(args.iter_mut());
                    }
                    "nullif" => self.mixed(args.iter_mut()),
                    "max" | "min" | "count" | "any_value" => {}
                    n if n.starts_with("json_") || n.starts_with("__") => {}
                    _ => args.iter_mut().for_each(|a| self.truth_number(a)),
                }
            }
            _ => {}
        }
    }
}
