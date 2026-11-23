//! A partition bound's value, read as its key column holds it.

use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::Expr;
use spg_storage::{ColumnSchema, DataType, PartitionBound, Value};

use crate::{Engine, EngineError};

impl Engine {
    /// A bound's value as its key column holds it: a timestamptz literal is
    /// a wall clock in the session's zone, any other value is converted to
    /// the column's type.
    pub(crate) fn bound_value(
        &self,
        e: &Expr,
        col: &ColumnSchema,
    ) -> Result<Value<'static>, EngineError> {
        let sess = self.dml_session();
        let ctx = crate::eval::EvalContext::new(&[], None).with_session(&sess);
        let row = spg_storage::Row::new(Vec::new());
        if col.ty == DataType::Timestamptz && crate::eval::is_unknown_string_literal(e) {
            let cast = Expr::Cast {
                expr: Box::new(e.clone()),
                target: spg_sql::ast::CastTarget::Timestamptz,
            };
            return crate::eval::eval_expr(&cast, &row, &ctx).map_err(EngineError::Eval);
        }
        let v = crate::eval::eval_expr(e, &row, &ctx).map_err(EngineError::Eval)?;
        // a char(n) key's bound is the blank-padded value the column holds
        if let DataType::Char(_) = col.ty
            && !v.is_null()
        {
            let text = Value::Text(crate::eval::value_to_text(&v).into());
            // kept as text, which is what a catalog reads it back as
            return match crate::conversions::coerce_value(text, col.ty, &col.name, 0)? {
                Value::BpChar(s) => Ok(Value::Text(s)),
                other => Ok(other),
            };
        }
        match (&v, col.ty) {
            (Value::Text(_), DataType::Text | DataType::Varchar(_) | DataType::Char(_)) => Ok(v),
            (_, DataType::Text | DataType::Varchar(_) | DataType::Char(_)) if !v.is_null() => {
                Ok(Value::Text(crate::eval::value_to_text(&v).into()))
            }
            _ => crate::conversions::coerce_value(v, col.ty, &col.name, 0),
        }
    }
}

/// A key column's value as the bound its type compares by.
pub(super) fn column_bound(v: Value<'static>, ty: DataType) -> PartitionBound {
    if super::valued_kind(ty) {
        return PartitionBound::Value(v);
    }
    match v {
        Value::Int(n) => PartitionBound::Int(n),
        Value::BigInt(n) => PartitionBound::BigInt(n),
        Value::SmallInt(n) => PartitionBound::SmallInt(n),
        Value::Date(d) => PartitionBound::Date(d),
        Value::Timestamp(m) => PartitionBound::TimestampTz(m),
        other => {
            let text = match other {
                Value::Text(s) => String::from(s.as_ref()),
                o => crate::eval::value_to_text(&o),
            };
            debug_assert!(super::bound_text_kind(ty));
            PartitionBound::Text(text)
        }
    }
}
