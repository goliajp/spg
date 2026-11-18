//! `XMLTABLE(…)` in FROM, materialised: the document parsed, the row
//! XPath run over it, and each column's XPath run from every row node,
//! its result read by the column type's input as PostgreSQL 18.6 reads it.

use alloc::borrow::Cow;
use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{CastTarget, Expr, Literal, SrcToken, TableRef, XmlTable, XmlTableColumn};
use spg_storage::{Catalog, ColumnSchema, DataType, Row, Value};

use crate::eval::xpath::table::{self as xt, Target};
use crate::eval::{self, EvalContext, EvalError};
use crate::{Engine, EngineError};

fn raised(sqlstate: &'static str, message: String) -> EngineError {
    EngineError::Eval(EvalError::Raised {
        sqlstate: Cow::Borrowed(sqlstate),
        message,
    })
}

fn at(token: SrcToken, e: EngineError) -> EngineError {
    EngineError::At {
        token,
        inner: Box::new(e),
    }
}

fn cast(e: Expr, target: CastTarget) -> Expr {
    Expr::Cast {
        expr: Box::new(e),
        target,
    }
}

/// The type a column is declared with, as a value of it describes.
fn declared(ty: &CastTarget, cat: Option<&Catalog>) -> DataType {
    let probe = cast(Expr::Literal(Literal::Null), ty.clone());
    crate::describe::describe_expr_in(&probe, &[], cat).map_or(DataType::Text, |s| s.ty)
}

fn text_like(t: DataType) -> bool {
    matches!(
        t,
        DataType::Text | DataType::Varchar(_) | DataType::Char(_) | DataType::Name
    )
}

fn numeric(t: DataType) -> bool {
    matches!(
        t,
        DataType::SmallInt
            | DataType::Int
            | DataType::BigInt
            | DataType::Float
            | DataType::Real
            | DataType::Numeric { .. }
            | DataType::Oid
    )
}

/// The item's columns, renamed by the alias list.
pub(crate) fn schema(
    t: &TableRef,
    cat: Option<&Catalog>,
) -> Result<Vec<ColumnSchema>, EngineError> {
    let xt = t
        .xml_table
        .as_deref()
        .expect("caller guards an XMLTABLE item");
    if t.unnest_column_aliases.len() > xt.columns.len() {
        return Err(EngineError::Unsupported(alloc::format!(
            "XMLTABLE function has {} columns available but {} columns specified",
            xt.columns.len(),
            t.unnest_column_aliases.len()
        )));
    }
    Ok((xt.columns.iter().enumerate())
        .map(|(i, c)| {
            let name = t.unnest_column_aliases.get(i).unwrap_or(&c.name).clone();
            let ty = c.ty.as_ref().map_or(DataType::Int, |ty| declared(ty, cat));
            ColumnSchema::new(name, ty, true)
        })
        .collect())
}

/// One column, ready to read rows.
struct Column<'a> {
    def: &'a XmlTableColumn,
    ty: DataType,
    path: Option<xt::Path>,
    /// the default, when it reads nothing that changes: evaluated once
    fixed_default: Option<Value<'static>>,
}

struct Reader<'a> {
    ctx: EvalContext<'a>,
    row: Row<'static>,
}

impl Reader<'_> {
    fn eval(&self, e: &Expr) -> Result<Value<'static>, EngineError> {
        eval::eval_expr(e, &self.row, &self.ctx).map_err(EngineError::Eval)
    }

    /// `text` read by the input of the column's type.
    fn input(&self, c: &Column<'_>, text: String) -> Result<Value<'static>, EngineError> {
        let ty = c.def.ty.as_ref().expect("a typed column");
        match c.ty {
            DataType::Xml => Ok(Value::Xml(Cow::Owned(text))),
            t if matches!(t, DataType::Varchar(_) | DataType::Char(_)) => {
                crate::conversions::coerce_value(Value::text(text), t, &c.def.name, 0)
            }
            _ => self.eval(&cast(Expr::Literal(Literal::String(text)), ty.clone())),
        }
    }

    /// The default's value as the column's type. An untyped literal is
    /// read by the type's input; another value is coerced, and one of a
    /// type that does not coerce is refused, as PostgreSQL refuses it.
    fn default_value(&self, c: &Column<'_>, e: &Expr) -> Result<Value<'static>, EngineError> {
        let ty = c.def.ty.as_ref().expect("a typed column");
        if let Expr::Literal(Literal::Null) = e {
            return Ok(Value::Null);
        }
        if let Expr::Literal(Literal::String(s)) = e {
            // the input is read where the literal is; a length is checked
            // when the value is used, which has no place in the text
            if let (DataType::Xml, Some(err)) = (c.ty, eval::xpath::content_refusal(s)) {
                return Err(at(c.def.default_at, EngineError::Eval(err)));
            }
            let placed = !matches!(c.ty, DataType::Varchar(_) | DataType::Char(_));
            return (self.input(c, s.clone())).map_err(|err| {
                if placed {
                    at(c.def.default_at, err)
                } else {
                    err
                }
            });
        }
        let cat = self.ctx.catalog;
        let from = crate::describe::describe_expr_in(e, &[], cat).map(|s| s.ty);
        // what has no implicit or assignment cast to the column's type
        let refused = from.is_some_and(|f| match c.ty {
            DataType::Xml | DataType::Bool => f != c.ty,
            t if text_like(t) => false,
            t if numeric(t) => !numeric(f),
            _ => numeric(f) || text_like(f) || f == DataType::Bool,
        });
        if refused {
            let shown = |t| crate::conversions::pg_type_name_for_error_opt(Some(t));
            return Err(at(
                c.def.default_at,
                raised(
                    "42804",
                    alloc::format!(
                        "argument of XMLTABLE must be type {}, not type {}",
                        shown(c.ty),
                        shown(from.unwrap_or(DataType::Text))
                    ),
                ),
            ));
        }
        // a value of the column's own type keeps its precision: PostgreSQL
        // coerces a default to the type, its modifier only through a cast
        // (`numeric(5,2) DEFAULT 1.005` is 1.005, `DEFAULT 7` is 7.00)
        if from.is_some_and(|f| core::mem::discriminant(&f) == core::mem::discriminant(&c.ty))
            && !text_like(c.ty)
        {
            return self.eval(e);
        }
        match c.ty {
            t if text_like(t) => match self.eval(e)? {
                Value::Null => Ok(Value::Null),
                v => self.input(c, eval::value_to_text(&v)),
            },
            _ => self.eval(&cast(e.clone(), ty.clone())),
        }
    }
}

/// Whether `e` reads nothing that can change between rows.
fn fixed(e: &Expr) -> bool {
    match e {
        Expr::Literal(_) => true,
        Expr::Cast { expr, .. } => fixed(expr),
        Expr::Binary { lhs, rhs, .. } => fixed(lhs) && fixed(rhs),
        Expr::Unary { expr, .. } => fixed(expr),
        _ => false,
    }
}

fn text_of(v: &Value<'_>) -> String {
    match v {
        Value::Text(s) | Value::Xml(s) => String::from(s.as_ref()),
        other => eval::value_to_text(other),
    }
}

impl Engine {
    /// The rows and columns of the XMLTABLE item `t`.
    pub(crate) fn xml_table_rows(
        &self,
        t: &TableRef,
    ) -> Result<(Vec<Row<'static>>, Vec<ColumnSchema>), EngineError> {
        let cat = self.active_catalog();
        let schema = schema(t, Some(cat))?;
        let xt: &XmlTable = t
            .xml_table
            .as_deref()
            .expect("caller guards an XMLTABLE item");
        let reader = Reader {
            ctx: EvalContext::new(&[], None).with_catalog(cat),
            row: Row::new(Vec::new()),
        };
        let mut cols = Vec::new();
        for (c, sc) in xt.columns.iter().zip(&schema) {
            if c.default
                .as_ref()
                .is_some_and(crate::aggregate::contains_aggregate)
            {
                let message =
                    String::from("aggregate functions are not allowed in functions in FROM");
                return Err(at(c.default_at, raised("42803", message)));
            }
            if let Some(ty) = &c.ty {
                reader.eval(&cast(Expr::Literal(Literal::Null), ty.clone()))?;
            }
            let mut col = Column {
                def: c,
                ty: sc.ty,
                path: None,
                fixed_default: None,
            };
            if let Some(d) = (c.default.as_ref()).filter(|d| !c.default_reads_columns && fixed(d)) {
                col.fixed_default = Some(reader.default_value(&col, d)?);
            }
            cols.push(col);
        }
        if let Expr::Literal(Literal::String(s)) = &xt.doc
            && let Some(e) = eval::xpath::content_refusal(s)
        {
            return Err(at(xt.doc_at, EngineError::Eval(e)));
        }
        // a view's definition is analysed, not run
        if self.defining_view() {
            return Ok((Vec::new(), schema));
        }
        let src = match &xt.doc {
            Expr::Literal(Literal::String(s)) => s.clone(),
            doc => match reader.eval(doc)? {
                Value::Null => return Ok((Vec::new(), schema)),
                Value::Xml(s) => s.into_owned(),
                other => {
                    let shown = crate::conversions::pg_type_name_for_error_opt(other.data_type());
                    let msg =
                        alloc::format!("argument of XMLTABLE must be type xml, not type {shown}");
                    return Err(at(xt.doc_at, raised("42804", msg)));
                }
            },
        };
        let mut map = Vec::new();
        let mut default_ns = false;
        for (prefix, uri) in &xt.namespaces {
            let uri = match reader.eval(uri)? {
                Value::Null => {
                    return Err(raised(
                        "22004",
                        String::from("namespace URI must not be null"),
                    ));
                }
                v => text_of(&v),
            };
            match prefix {
                Some(p) => map.push((p.clone(), uri)),
                None => default_ns = true,
            }
        }
        let mut table = xt::document(&src, map).map_err(EngineError::Eval)?;
        if default_ns {
            return Err(raised(
                "0A000",
                String::from("DEFAULT namespace is not supported"),
            ));
        }
        let row_path = match reader.eval(&xt.row)? {
            Value::Null => {
                return Err(raised(
                    "22004",
                    String::from("row filter expression must not be null"),
                ));
            }
            v => xt::row_path(&text_of(&v)).map_err(EngineError::Eval)?,
        };
        for col in cols.iter_mut().filter(|c| c.def.ty.is_some()) {
            let path = match &col.def.path {
                Some(p) => reader.eval(p)?,
                None => Value::text(col.def.name.clone()),
            };
            if path.is_null() {
                let msg = alloc::format!(
                    "column filter expression must not be null\nDETAIL:  Filter for column \"{}\" is null.",
                    col.def.name
                );
                return Err(raised("22004", msg));
            }
            col.path = Some(xt::column_path(&text_of(&path)).map_err(EngineError::Eval)?);
        }
        let n = table.select(&row_path).map_err(EngineError::Eval)?;
        let mut rows = Vec::with_capacity(n);
        for i in 0..n {
            let mut cells = Vec::with_capacity(cols.len());
            for col in &cols {
                cells.push(reader.cell(&table, i, col)?);
            }
            rows.push(Row::new(cells));
        }
        Ok((rows, schema))
    }
}

impl Reader<'_> {
    fn cell(
        &self,
        table: &xt::Table,
        i: usize,
        c: &Column<'_>,
    ) -> Result<Value<'static>, EngineError> {
        let Some(path) = &c.path else {
            return Ok(Value::Int(i32::try_from(i + 1).unwrap_or(i32::MAX)));
        };
        let target = match c.ty {
            DataType::Xml => Target::Xml,
            t if numeric(t) => Target::Numeric,
            _ => Target::Other,
        };
        let mut v = match table.cell(i, path, target).map_err(EngineError::Eval)? {
            Some(text) => self.input(c, text)?,
            None => Value::Null,
        };
        if v.is_null() {
            v = match (&c.fixed_default, &c.def.default) {
                (Some(d), _) => d.clone(),
                (None, Some(e)) => self.default_value(c, e)?,
                (None, None) => Value::Null,
            };
        }
        if v.is_null() && c.def.not_null {
            let msg = alloc::format!("null is not allowed in column \"{}\"", c.def.name);
            return Err(raised("22004", msg));
        }
        Ok(v)
    }
}
