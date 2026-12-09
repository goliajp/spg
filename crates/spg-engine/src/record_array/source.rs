//! Whether a record given to a row type is already one of the type, which
//! only the expression it comes from says: a record of the type is copied
//! as it is, any other is fitted to the type's fields.

use alloc::string::String;

use spg_sql::ast::{CallSyntax, CastTarget, Expr, Literal};
use spg_storage::{Catalog, ColumnSchema, DataType, Row, Value};

use crate::eval::{EvalContext, EvalError};

/// The internal call a record read back as stored is answered through:
/// `__stored_record(<record>, '<key>')`, `<key>[]` for an array of them.
pub(crate) const STORED: &str = "__stored_record";

/// The row type `e` answers, `k[]` for an array of them: a column of the
/// type, a cast to it, a field assigned in one, an element of an array of
/// them, a record read back as stored. `None` for any other expression.
pub(crate) fn row_type_of(e: &Expr, columns: &[ColumnSchema], cat: &Catalog) -> Option<String> {
    match e {
        Expr::Column(c) => column_row_type(column_of(c, columns)?),
        Expr::Cast {
            target: CastTarget::Named(n),
            ..
        } => named_row_type(cat, n),
        Expr::FunctionCall { name, args, .. } => match (name.as_str(), args.as_slice()) {
            (STORED, [_, Expr::Literal(Literal::String(key))]) if !key.is_empty() => {
                Some(key.clone())
            }
            ("__field_assign", [base, ..]) => row_type_of(base, columns, cat),
            // an element put into an array of the type keeps it one when it is of the type
            ("__array_assign", [base, _, value]) => {
                let array = row_type_of(base, columns, cat)?;
                let element = row_type_of(value, columns, cat)?;
                (array.strip_suffix("[]") == Some(element.as_str())).then_some(array)
            }
            _ => None,
        },
        // a subquery answering its one column's record, as its literal does
        Expr::ScalarSubquery(s) => named_row_type(cat, &crate::row_typeof::subquery_row(s, cat)?),
        // a field of a record of a row type, of the row type the field declares
        Expr::FieldAccess { base, field } => {
            let key = row_type_of(base, columns, cat).filter(|k| !k.ends_with("[]"))?;
            let def = crate::plpgsql::row_types::composite_def(cat, &key)?;
            let at = def.fields.iter().position(|(f, _)| f == field)?;
            let inner = def.field_user_types.get(at)?.clone()?;
            crate::plpgsql::row_types::composite_def(cat, &inner).map(|_| inner)
        }
        Expr::ArraySubscript { target, .. } => {
            let array = row_type_of(target, columns, cat)?;
            array.strip_suffix("[]").map(String::from)
        }
        Expr::Array(items) => {
            let first = row_type_of(items.first()?, columns, cat)?;
            let same = |e| row_type_of(e, columns, cat).as_deref() == Some(first.as_str());
            (!first.ends_with("[]") && items.iter().all(same)).then(|| first + "[]")
        }
        _ => None,
    }
}

/// The column `c` names among `columns`, which a join or a MERGE names
/// `item.column`: by its qualifier, else by its name alone when it is the
/// only one so named.
fn column_of<'c>(
    c: &spg_sql::ast::ColumnName,
    columns: &'c [ColumnSchema],
) -> Option<&'c ColumnSchema> {
    let suffix = alloc::format!(".{}", c.name);
    if let Some(q) = &c.qualifier {
        let prefix = alloc::format!("{q}.");
        let full = |col: &&ColumnSchema| col.name.strip_suffix(&suffix) == Some(q.as_str());
        // over one relation its columns go by their names
        let named = !columns.iter().any(|col| col.name.starts_with(&prefix));
        let bare = |col: &&ColumnSchema| named && col.name == c.name;
        return columns
            .iter()
            .find(full)
            .or_else(|| columns.iter().find(bare));
    }
    if let Some(col) = columns.iter().find(|col| col.name == c.name) {
        return Some(col);
    }
    let mut ends = columns.iter().filter(|col| col.name.ends_with(&suffix));
    ends.next().filter(|_| ends.next().is_none())
}

/// The row type a written type name names, `k[]` for an array of them.
pub(crate) fn named_row_type(cat: &Catalog, written: &str) -> Option<String> {
    let relation = || {
        Some((
            crate::system_catalog::row_types::row_type_key(cat, written)?,
            false,
        ))
    };
    let (key, array) =
        crate::user_type_arrays::resolve_type_name(cat, written).or_else(relation)?;
    crate::plpgsql::row_types::composite_def(cat, &key)?;
    Some(if array {
        alloc::format!("{key}[]")
    } else {
        key
    })
}

/// The row type a column holds, `k[]` for an array of them; a domain over
/// one is the domain's to check.
pub(crate) fn column_row_type(col: &ColumnSchema) -> Option<String> {
    if col.user_domain_type.is_some() {
        return None;
    }
    let key = col
        .user_composite_type
        .as_deref()
        .filter(|k| !k.is_empty())?;
    Some(match col.ty {
        DataType::TextArray => alloc::format!("{key}[]"),
        _ => String::from(key),
    })
}

/// What an expression gives a column of a row type.
#[derive(Default)]
pub(crate) enum Source {
    /// A record of the row type, `k[]` an array of them: [`row_type_of`].
    Typed(String),
    /// A `ROW(…)`, with the row type each argument has, where it has one.
    Row(alloc::vec::Vec<Option<String>>),
    /// A row of a relation that is of no type: a derived table's, a CTE's.
    Anonymous,
    #[default]
    Other,
}

/// [`Source::Other`], for where no expression gives the value.
pub(crate) static OTHER: Source = Source::Other;

impl Source {
    /// What `e`, over `columns`, gives.
    pub(crate) fn of(e: &Expr, columns: &[ColumnSchema], cat: &Catalog) -> Self {
        if let Some(key) = row_type_of(e, columns, cat) {
            return Self::Typed(key);
        }
        match e {
            Expr::FunctionCall { name, args, .. } if name.eq_ignore_ascii_case("row") => {
                Self::Row(args.iter().map(|a| row_type_of(a, columns, cat)).collect())
            }
            Expr::FunctionCall { name, args, .. }
                if name == STORED
                    && matches!(args.get(1), Some(Expr::Literal(Literal::String(k))) if k.is_empty()) =>
            {
                Self::Anonymous
            }
            _ => Self::Other,
        }
    }

    /// What a VALUES list's `e` gives, under `cat` where there is one.
    pub(crate) fn of_values(e: &Expr, cat: Option<&Catalog>) -> Self {
        cat.map_or_else(Self::default, |c| Self::of(e, &[], c))
    }

    /// Whether it is a record of `col`'s row type, or an array of them.
    pub(crate) fn is_columns(&self, col: &ColumnSchema) -> bool {
        matches!(self, Self::Typed(k) if Some(k) == column_row_type(col).as_ref())
    }
}

/// `lit`, a relation's row that is of no type, as the call that says so.
pub(crate) fn anonymous(lit: Expr) -> Expr {
    Expr::FunctionCall {
        syntax: CallSyntax::Written,
        name: String::from(STORED),
        args: alloc::vec![lit, Expr::Literal(Literal::String(String::new()))],
    }
}

/// `lit`, a record or an array of records of the row type `key` (`k[]`),
/// as the cast to the type that reads it back as stored.
pub(crate) fn stored(lit: Expr, key: &str) -> Expr {
    let written = match key.strip_suffix("[]") {
        Some(k) => alloc::format!("{}[]", spg_sql::namespace::written_key(k)),
        None => spg_sql::namespace::written_key(key),
    };
    let call = Expr::FunctionCall {
        syntax: CallSyntax::Written,
        name: String::from(STORED),
        args: alloc::vec![lit, Expr::Literal(Literal::String(String::from(key)))],
    };
    Expr::Cast {
        expr: alloc::boxed::Box::new(call),
        target: CastTarget::Named(written),
    }
}

/// A UNION's result columns where an arm answers records of another row
/// type than the head's, or of none: records of no type, keyed empty.
pub(crate) fn union_row_types(columns: &mut [ColumnSchema], arm: &[ColumnSchema]) {
    for (col, other) in columns.iter_mut().zip(arm) {
        let rows = col.ty == DataType::Jsonb && other.ty == DataType::Jsonb;
        if rows
            && other.user_composite_type.is_some()
            && col.user_composite_type != other.user_composite_type
        {
            col.user_composite_type = Some(String::new());
        }
    }
}

/// [`STORED`]'s answer: its record, or each of its array's, relabelled and
/// coerced to the type's fields but not fitted to their modifiers.
pub(crate) fn eval_stored(
    args: &[Expr],
    row: &Row<'static>,
    ctx: &EvalContext<'_>,
) -> Result<Value<'static>, EvalError> {
    let (Some(arg), Some(Expr::Literal(Literal::String(key))), Some(cat)) =
        (args.first(), args.get(1), ctx.catalog)
    else {
        return Err(EvalError::TypeMismatch {
            detail: String::from("malformed stored record"),
        });
    };
    let v = crate::eval::eval_expr(arg, row, ctx)?.into_owned();
    let (stem, array) = key
        .strip_suffix("[]")
        .map_or((key.as_str(), false), |k| (k, true));
    let Some(def) = crate::plpgsql::row_types::composite_def(cat, stem) else {
        return Ok(v);
    };
    if array {
        return crate::record_array::assigned_of_type(v, &def, cat, true);
    }
    crate::eval::read_stored_composite(v, &def, Some(cat))
}
