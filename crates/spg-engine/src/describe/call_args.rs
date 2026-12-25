//! A call's arguments, each typed when first asked for and once: a call's
//! type asks for its first argument's in several places, and typing it anew
//! in each doubled the work at every level of a nested call.

use alloc::vec::Vec;
use core::cell::OnceCell;

use spg_sql::ast::{CallSyntax, Expr};
use spg_storage::{Catalog, ColumnSchema, DataType};

use super::{ExprShape, describe_expr_in, routine_shape};

/// What typing an expression tells: its shape and, for a call, whether its
/// arguments' types chose what it reaches.
pub(crate) struct Typed {
    pub(super) shape: Option<ExprShape>,
    pub(super) reached: bool,
}

impl Typed {
    pub(crate) fn of(e: &Expr, cols: &[ColumnSchema], cat: Option<&Catalog>) -> Self {
        if let Expr::FunctionCall { args, .. } = e {
            crate::bump_counter!(crate::cost_counters::EXPRESSION_TYPINGS);
            return routine_shape::typed_call(e, &CallArgs::new(args, cols, cat));
        }
        Self {
            shape: describe_expr_in(e, cols, cat),
            reached: false,
        }
    }

    pub(crate) fn ty(&self) -> Option<DataType> {
        self.shape.as_ref().map(|s| s.ty)
    }

    /// Whether `e`, typed so, is a call of overloads that return different
    /// types, none of them chosen.
    pub(crate) fn overload_open(&self, e: &Expr, cat: &Catalog) -> bool {
        matches!(e, Expr::FunctionCall { name, syntax: CallSyntax::Written, .. }
            if !self.reached && crate::default_text::user_call_args::returns_differ(cat, name))
    }
}

pub(crate) struct CallArgs<'a> {
    pub(crate) exprs: &'a [Expr],
    pub(crate) cols: &'a [ColumnSchema],
    pub(crate) cat: Option<&'a Catalog>,
    typed: Vec<OnceCell<Typed>>,
}

impl<'a> CallArgs<'a> {
    pub(crate) fn new(
        exprs: &'a [Expr],
        cols: &'a [ColumnSchema],
        cat: Option<&'a Catalog>,
    ) -> Self {
        let typed = exprs.iter().map(|_| OnceCell::new()).collect();
        Self {
            exprs,
            cols,
            cat,
            typed,
        }
    }

    pub(crate) fn typed(&self, i: usize) -> Option<&Typed> {
        let cell = self.typed.get(i)?;
        Some(cell.get_or_init(|| Typed::of(&self.exprs[i], self.cols, self.cat)))
    }

    pub(super) fn shape(&self, i: usize) -> Option<&ExprShape> {
        self.typed(i)?.shape.as_ref()
    }

    pub(crate) fn ty(&self, i: usize) -> Option<DataType> {
        self.typed(i)?.ty()
    }

    /// Each argument with its type.
    pub(super) fn inputs(&self) -> Vec<(&'a Expr, Option<DataType>)> {
        (self.exprs.iter().enumerate())
            .map(|(i, e)| (e, self.ty(i)))
            .collect()
    }

    /// `f` over these arguments typed without the catalog, which are these
    /// ones where there is none.
    pub(super) fn without_catalog<T>(&self, f: impl FnOnce(&CallArgs<'_>) -> T) -> T {
        match self.cat {
            None => f(self),
            Some(_) => f(&CallArgs::new(self.exprs, self.cols, None)),
        }
    }
}
