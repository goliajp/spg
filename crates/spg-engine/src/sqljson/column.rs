//! A JSON_TABLE column, read over its row's item by the rules of the call
//! its kind stands for: EXISTS as JSON_EXISTS, a formatted column (FORMAT
//! JSON, a json or array type, a wrapper or quotes clause) as JSON_QUERY,
//! any other as JSON_VALUE. Its errors name it.

use spg_sql::ast::{
    CastTarget, ColumnTypeName, Expr, JsonTableColumn, JsonTableOnBehavior as B, JsonWrapper,
    Literal,
};
use spg_storage::{Row, Value};

use super::targets::{is_array, is_json};
use super::{Call, Kind, raised};
use crate::eval::{EvalContext, EvalError};
use crate::json::JsonValue;

static NULL: Expr = Expr::Literal(Literal::Null);

/// What a JSON_TABLE column declares, its behaviors as `(keyword, DEFAULT)`.
pub(crate) struct ColumnSpec<'a> {
    pub(crate) name: &'a str,
    pub(crate) exists: bool,
    pub(crate) formatted: bool,
    pub(crate) target: CastTarget,
    pub(crate) wrapper: &'a str,
    pub(crate) omit_quotes: bool,
    pub(crate) on_empty: (&'a str, &'a Expr),
    pub(crate) on_error: (&'a str, &'a Expr),
}

/// A behavior as `(keyword, DEFAULT)`; the unwritten one is the column's default.
fn behavior(b: &B) -> (&'static str, &Expr) {
    match b {
        B::Null => ("", &NULL),
        B::Error => ("error", &NULL),
        B::EmptyArray => ("empty array", &NULL),
        B::EmptyObject => ("empty object", &NULL),
        B::True => ("true", &NULL),
        B::False => ("false", &NULL),
        B::Unknown => ("unknown", &NULL),
        B::Default(e) => ("default", e),
    }
}

/// A declared column type as the cast that reads a value as it.
pub(crate) fn cast_target(ty: &ColumnTypeName) -> CastTarget {
    match spg_sql::parser::parse_expression(&alloc::format!("NULL::{ty}")) {
        Ok(Expr::Cast { target, .. }) => target,
        _ => CastTarget::Text,
    }
}

/// What PostgreSQL refuses in a column's DEFAULT that the parser cannot
/// tell, and each constant DEFAULT read as its type, before any row.
pub(crate) fn check_column_defaults(
    cols: &[JsonTableColumn],
    row: &Row<'static>,
    ctx: &EvalContext<'_>,
) -> Result<(), crate::EngineError> {
    for c in cols {
        if let JsonTableColumn::Nested { columns, .. } = c {
            check_column_defaults(columns, row, ctx)?;
        }
        let Some(spec) = ColumnSpec::of(c) else {
            continue;
        };
        // a column's error points at it
        for (kw, d) in [spec.on_empty, spec.on_error] {
            let mut aggregate = false;
            crate::describe::walk_expr(d, &mut |e| {
                aggregate |= matches!(e, Expr::FunctionCall { name, .. }
                    if crate::aggregate::is_aggregate_name(name));
            });
            if aggregate && kw == "default" {
                let msg = "aggregate functions are not allowed in functions in FROM";
                return Err(crate::EngineError::Eval(raised("42803", msg)));
            }
            if kw == "default"
                && let Expr::FunctionCall { name, .. } = d
                && crate::table_fn_shape::is_set_call(name)
            {
                let msg = "DEFAULT expression must not return a set";
                return Err(crate::EngineError::Eval(raised("42804", msg)));
            }
            let mut column = None;
            crate::describe::walk_expr(d, &mut |e| {
                if let (None, Expr::Column(c)) = (&column, e) {
                    column = Some(c.token);
                }
            });
            if let (Some(token), "default") = (column, kw) {
                let inner = raised(
                    "42804",
                    "DEFAULT expression must not contain column references",
                );
                return Err(crate::EngineError::At {
                    token,
                    inner: alloc::boxed::Box::new(crate::EngineError::Eval(inner)),
                });
            }
        }
        spec.read_constant_defaults(row, ctx)
            .map_err(crate::EngineError::Eval)?;
    }
    Ok(())
}

impl<'a> ColumnSpec<'a> {
    /// The spec of a Regular column, `None` for any other.
    pub(crate) fn of(col: &'a JsonTableColumn) -> Option<Self> {
        let JsonTableColumn::Regular {
            name,
            ty,
            exists,
            format_json,
            wrapper,
            omit_quotes,
            on_empty,
            on_error,
            ..
        } = col
        else {
            return None;
        };
        let target = cast_target(ty);
        let formatted = *format_json
            || *wrapper != JsonWrapper::Unspecified
            || omit_quotes.is_some()
            || is_json(&target)
            || is_array(&target);
        Some(Self {
            name,
            exists: *exists,
            formatted,
            target,
            wrapper: match wrapper {
                JsonWrapper::Conditional => "conditional",
                JsonWrapper::Unconditional => "unconditional",
                JsonWrapper::Without => "without",
                JsonWrapper::Unspecified => "",
            },
            omit_quotes: *omit_quotes == Some(true),
            on_empty: behavior(on_empty),
            on_error: behavior(on_error),
        })
    }
}

impl ColumnSpec<'_> {
    fn call(&self) -> Call<'_> {
        let kind = match (self.exists, self.formatted) {
            (true, _) => Kind::Exists,
            (_, true) => Kind::Query,
            _ => Kind::Value,
        };
        Call {
            kind,
            item: &NULL,
            path: &NULL,
            target: self.target.clone(),
            wrapper: self.wrapper,
            omit_quotes: self.omit_quotes,
            on_empty: self.on_empty,
            on_error: self.on_error,
            passing: &[],
            column: Some(self.name),
        }
    }

    /// The column's value over the items its path found, or the error the
    /// path raised finding them.
    pub(crate) fn value(
        &self,
        items: Result<alloc::vec::Vec<JsonValue>, EvalError>,
        row: &Row<'static>,
        ctx: &EvalContext<'_>,
    ) -> Result<Value<'static>, EvalError> {
        self.call().finish(items, row, ctx)
    }

    /// A constant DEFAULT read as the column's type, which PostgreSQL does
    /// before any row is read.
    pub(crate) fn read_constant_defaults(
        &self,
        row: &Row<'static>,
        ctx: &EvalContext<'_>,
    ) -> Result<(), EvalError> {
        let call = self.call();
        for (kw, d) in [self.on_empty, self.on_error] {
            if kw == "default" && matches!(d, Expr::Literal(_)) {
                call.cast(d.clone(), row, ctx)?;
            }
        }
        Ok(())
    }
}
