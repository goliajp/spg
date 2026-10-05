//! Writing a typed expression into a column of another type, as
//! PostgreSQL does it for INSERT, UPDATE, ON CONFLICT and MERGE. An
//! expression whose type is settled before the statement runs (a column,
//! a cast, a call, a number or a boolean, of a built-in type or one made
//! here) either converts by the assignment rule
//! of [`crate::casts::assignable`] or is refused with 42804. A string
//! literal, NULL, a parameter and anything else whose type is not settled
//! are left to the column's own input, as before.

use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{CastTarget, Expr, Literal, SelectStatement};
use spg_storage::{Catalog, ColumnSchema, DataType};

use spg_sql::namespace::display_key;

use crate::EngineError;
use crate::system_catalog::pg_type_oid;

mod statements;

/// The relations an expression may name columns of, each with the names
/// a qualifier reaches it by.
struct Scope<'a> {
    tables: Vec<(Vec<String>, &'a [ColumnSchema])>,
}

impl<'a> Scope<'a> {
    fn of(cat: &'a Catalog, key: &str, alias: Option<&str>, extra: &[&str]) -> Option<Self> {
        let t = cat.get(key)?;
        let mut names: Vec<String> = alloc::vec![String::from(spg_sql::namespace::bare_of(key))];
        names.extend(alias.map(String::from));
        names.extend(extra.iter().map(|n| String::from(*n)));
        Some(Self {
            tables: alloc::vec![(names, t.schema().columns.as_slice())],
        })
    }

    fn column(&self, q: Option<&str>, name: &str) -> Option<&'a ColumnSchema> {
        let mut found = self
            .tables
            .iter()
            .filter(|(names, _)| q.is_none_or(|q| names.iter().any(|n| n == q)))
            .filter_map(|(_, cols)| cols.iter().find(|c| c.name == name));
        let col = found.next()?;
        found.next().is_none().then_some(col)
    }
}

/// The one type several settled types resolve to, the untyped literals
/// among them left out: text when nothing else is left.
fn resolved(types: &[DataType]) -> Option<DataType> {
    match types.first() {
        None => Some(DataType::Text),
        Some(&t) if types.iter().all(|&u| u == t) => Some(t),
        Some(_) => crate::describe::common_type(types),
    }
}

fn untyped(e: &Expr) -> bool {
    matches!(e, Expr::Literal(Literal::String(_) | Literal::Null))
}

/// A settled type: a built-in one, or one made here, with the built-in
/// type a domain stands for (an enum or a composite stands for none).
enum Src {
    Builtin(DataType),
    Made { key: String, base: Option<DataType> },
}

impl Src {
    fn made(cat: &Catalog, key: &str) -> Self {
        let base = cat.domain_types().get(key).map(|d| d.base_type);
        Self::Made {
            key: String::from(key),
            base,
        }
    }

    fn base(&self) -> Option<DataType> {
        match self {
            Self::Builtin(t) => Some(*t),
            Self::Made { base, .. } => *base,
        }
    }

    fn shown(&self) -> String {
        match self {
            Self::Builtin(t) => crate::conversions::pg_type_name_for_error(*t),
            Self::Made { key, .. } => display_key(key),
        }
    }
}

/// The type of `e` when it is settled before any row is read.
fn settled(e: &Expr, scope: &Scope<'_>, cat: &Catalog) -> Option<Src> {
    let builtin = |t: Option<DataType>| t.map(Src::Builtin);
    match e {
        Expr::Literal(
            Literal::Integer(_)
            | Literal::Float(_)
            | Literal::Numeric { .. }
            | Literal::NumericBig(_)
            | Literal::Bool(_),
        ) => builtin(crate::describe::describe_expr_type(e, &[])),
        Expr::Column(c) => {
            let col = scope.column(c.qualifier.as_deref(), &c.name)?;
            match crate::user_type_arrays::column_user_type(cat, col) {
                None => Some(Src::Builtin(col.ty)),
                Some((k, false)) => Some(Src::made(cat, k)),
                Some(_) => None,
            }
        }
        Expr::Array(items) => {
            let types = items
                .iter()
                .filter(|x| !untyped(x))
                .map(|x| match settled(x, scope, cat) {
                    Some(Src::Builtin(t)) => Some(t),
                    _ => None,
                })
                .collect::<Option<Vec<_>>>()?;
            builtin(crate::user_type_arrays::array_of(resolved(&types)?))
        }
        Expr::FunctionCall { .. } => {
            let cols = match scope.tables.as_slice() {
                [(_, cols)] => cols,
                _ => &[][..],
            };
            builtin(crate::describe::describe_expr_in(e, cols, Some(cat)).map(|s| s.ty))
        }
        Expr::Cast { target, .. } => {
            if let CastTarget::Named(n) = target
                && let Some((k, array)) = crate::user_type_arrays::resolve_type_name(cat, n)
            {
                return (!array).then(|| Src::made(cat, &k));
            }
            builtin(crate::describe::describe_expr_type(e, &[]))
        }
        _ => None,
    }
}

/// Make `e` fit column `col`: refuse it, wrap it in the conversion the
/// assignment rule names, or leave it.
fn assign(
    e: &mut Expr,
    col: &ColumnSchema,
    scope: &Scope<'_>,
    cat: &Catalog,
    what: &str,
) -> Result<(), EngineError> {
    let Some(from) = settled(e, scope, cat) else {
        return Ok(());
    };
    // A type made here takes its own type; besides, an enum takes only an
    // untyped literal and a domain what its base type takes. A domain
    // stands for its base type as a source too.
    let to = match crate::user_type_arrays::column_user_type(cat, col) {
        None => col.ty,
        Some((k, false)) if matches!(&from, Src::Made { key, .. } if key == k) => return Ok(()),
        Some((k, false)) => match cat.domain_types().get(k) {
            Some(d)
                if from
                    .base()
                    .is_some_and(|f| crate::casts::assignable(f, d.base_type)) =>
            {
                d.base_type
            }
            Some(_) => return Err(refusal(col, &display_key(k), &from, what)),
            None if cat.enum_types().contains_key(k) => {
                return Err(refusal(col, &display_key(k), &from, what));
            }
            None => return Ok(()),
        },
        Some(_) => return Ok(()),
    };
    let stringy = |o: i64| matches!(o, 19 | 25 | 1042 | 1043);
    let Some(from_ty) = from.base() else {
        // an enum or a composite goes into a string by its text form
        if stringy(pg_type_oid(to)) {
            return Ok(());
        }
        let shown = crate::conversions::pg_type_name_for_error(to);
        return Err(refusal(col, &shown, &from, what));
    };
    if !crate::casts::assignable(from_ty, to) {
        let shown = crate::conversions::pg_type_name_for_error(to);
        return Err(refusal(col, &shown, &from, what));
    }
    // The column's own conversion does the rest, except into a string
    // from anything else, which a typed value reaches from INSERT …
    // SELECT. The length a string column declares is still the column's
    // to apply.
    let elements = crate::describe::array_element_type;
    let (f, t, suffix) = match (elements(from_ty), elements(to)) {
        (Some(a), Some(b)) => (pg_type_oid(a), pg_type_oid(b), "[]"),
        _ => (pg_type_oid(from_ty), pg_type_oid(to), ""),
    };
    if !stringy(t) || stringy(f) {
        return Ok(());
    }
    if let Ok(Expr::Cast { target, .. }) =
        spg_sql::parser::parse_expression(&alloc::format!("NULL::text{suffix}"))
    {
        let written = core::mem::replace(e, Expr::Literal(Literal::Null));
        *e = Expr::Cast {
            expr: Box::new(written),
            target,
        };
    }
    Ok(())
}

fn refusal(col: &ColumnSchema, to: &str, from: &Src, what: &str) -> EngineError {
    EngineError::Unsupported(alloc::format!(
        "column \"{}\" is of type {to} but {what} is of type {}\n\
         HINT:  You will need to rewrite or cast the expression.",
        col.name,
        from.shown(),
    ))
}

/// The columns a statement writes, in the order its values come.
fn targets<'a>(
    cols: &'a [ColumnSchema],
    named: Option<&[String]>,
) -> Vec<Option<&'a ColumnSchema>> {
    match named {
        Some(names) => names
            .iter()
            .map(|n| cols.iter().find(|c| c.name == *n))
            .collect(),
        None => cols.iter().map(Some).collect(),
    }
}

/// The scope of a SELECT's own FROM, when every item in it is a table.
fn select_scope<'a>(cat: &'a Catalog, s: &SelectStatement) -> Option<Scope<'a>> {
    let from = s.from.as_ref()?;
    let mut tables = Vec::new();
    for t in core::iter::once(&from.primary).chain(from.joins.iter().map(|j| &j.table)) {
        if !t.names_a_relation() || s.ctes.iter().any(|c| c.name == t.name) {
            return None;
        }
        let table = cat.get_written(&t.name, t.qualified)?;
        let mut names = alloc::vec![String::from(spg_sql::namespace::bare_of(&t.name))];
        names.extend(t.alias.clone());
        tables.push((names, table.schema().columns.as_slice()));
    }
    Some(Scope { tables })
}

fn assign_all(
    pairs: &mut [(String, Expr)],
    cols: &[ColumnSchema],
    scope: &Scope<'_>,
    cat: &Catalog,
) -> Result<(), EngineError> {
    for (name, e) in pairs {
        if let Some(col) = cols.iter().find(|c| c.name == *name) {
            let r = assign(e, col, scope, cat, "expression");
            located(r, spg_sql::element_position::Element::Set(name.clone()))?;
        }
    }
    Ok(())
}

/// An error about the value at `at`, so the host can point at it.
fn located(
    r: Result<(), EngineError>,
    at: spg_sql::element_position::Element,
) -> Result<(), EngineError> {
    r.map_err(|e| EngineError::Located {
        at,
        inner: Box::new(e),
    })
}
