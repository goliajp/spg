//! The one type PostgreSQL resolves sibling inputs to (a CASE's results,
//! COALESCE's arguments), in its order: a CASE's ELSE first, then its
//! results as written. Untyped string literals and NULLs take the type
//! the others resolve to. Within the string category every type casts
//! implicitly to every other, so the first input's type stands, but for a
//! varchar or char beside a name; numbers and date / time types widen.

use alloc::vec::Vec;

use spg_sql::ast::{Expr, Literal};
use spg_sql::interval_typmod::{IntervalFields, IntervalTypmod};
use spg_storage::{Catalog, ColumnSchema, DataType};

use super::ExprShape;

/// The NULL a CASE without an ELSE answers.
pub(crate) const NULL: Expr = Expr::Literal(Literal::Null);

fn string(t: DataType) -> bool {
    matches!(
        t,
        DataType::Text | DataType::Varchar(_) | DataType::Char(_) | DataType::Name
    )
}

/// What takes the others' type: a NULL, a parameter, a bare string.
fn untyped(e: &Expr) -> bool {
    matches!(
        e,
        Expr::Literal(Literal::Null | Literal::String(_)) | Expr::Placeholder(_)
    )
}

/// The type `types`, in PostgreSQL's order, resolve to.
pub(crate) fn resolved(types: &[DataType]) -> Option<DataType> {
    let first = *types.first()?;
    if types.iter().all(|t| string(*t)) {
        // a varchar or char casts to name implicitly and not back, so name
        // takes over from either; text, the preferred type, is kept
        let name = |t: &DataType| *t == DataType::Name;
        let narrow = matches!(first, DataType::Varchar(_) | DataType::Char(_));
        return Some(if narrow && types.iter().any(name) {
            DataType::Name
        } else {
            first
        });
    }
    Some(super::common_type(types).unwrap_or(first))
}

pub(crate) fn coalesce_type(types: &[DataType]) -> Option<DataType> {
    regclass_with_integer(types)
        .then_some(DataType::RegClass)
        .or_else(|| resolved(types))
}

pub(crate) fn regclass_with_integer(types: &[DataType]) -> bool {
    types.contains(&DataType::RegClass)
        && types.iter().all(|t| {
            matches!(
                t,
                DataType::RegClass | DataType::SmallInt | DataType::Int | DataType::BigInt
            )
        })
}

/// The shape of sibling inputs `inputs`, in PostgreSQL's order; `None` when
/// none can be described.
pub(super) fn shape_of<'e>(
    inputs: impl Iterator<Item = &'e Expr> + Clone,
    schema_cols: &[ColumnSchema],
    cat: Option<&Catalog>,
    name: &str,
    resolve: fn(&[DataType]) -> Option<DataType>,
) -> Option<ExprShape> {
    let types: Vec<DataType> = inputs
        .clone()
        .filter(|e| !untyped(e))
        .filter_map(|e| super::describe_expr_in(e, schema_cols, cat).map(|s| s.ty))
        .collect();
    let ty = match resolve(&types) {
        Some(t) => t,
        // all untyped: a string literal is text, as PostgreSQL resolves it
        None => {
            let probe = inputs
                .clone()
                .find(|e| !matches!(e, Expr::Literal(Literal::Null) | Expr::Placeholder(_)))
                .or_else(|| inputs.clone().next())?;
            super::describe_expr_in(probe, schema_cols, cat)?.ty
        }
    };
    // a length or precision survives only when every input has it
    let kept = inputs.clone().all(|e| {
        !untyped(e) && super::describe_expr_in(e, schema_cols, cat).is_some_and(|s| s.ty == ty)
    });
    Some(ExprShape {
        name: alloc::string::String::from(name),
        ty: if kept { ty } else { without_modifier(ty) },
        nullable: true,
    })
}

/// The type an untyped sibling is read as: [`without_modifier`], a bit string of any length.
pub(crate) fn for_untyped(t: DataType) -> DataType {
    match without_modifier(t) {
        DataType::Bit(_) => DataType::BitVarying(0),
        t => t,
    }
}

pub(crate) fn without_modifier(t: DataType) -> DataType {
    match t {
        DataType::Varchar(_) => DataType::Varchar(0),
        DataType::Char(_) => DataType::Char(0),
        DataType::Bit(_) => DataType::Bit(0),
        DataType::BitVarying(_) => DataType::BitVarying(0),
        DataType::Numeric { .. } => DataType::Numeric {
            precision: 0,
            scale: 0,
        },
        t => t,
    }
}

/// NULLIF is its first argument as the `=` it compares with reads it: a
/// varchar, or a char beside text, as text, a number widened to the
/// other's type.
pub(super) fn nullif_shape(args: &[Expr], schema_cols: &[ColumnSchema]) -> Option<ExprShape> {
    let [a, b] = args else {
        return None;
    };
    let first = super::describe_expr(a, schema_cols)?.ty;
    let other = (!untyped(b))
        .then(|| super::describe_expr(b, schema_cols).map(|s| s.ty))
        .flatten();
    let ty = match (first, other) {
        (_, Some(other)) if untyped(a) => without_modifier(other),
        (DataType::Varchar(_), _) => DataType::Text,
        (DataType::Char(_), Some(DataType::Text | DataType::Varchar(_))) => DataType::Text,
        (f, Some(o)) => match super::common_type(&[f, o]) {
            Some(c) if c != f && super::numeric_rank(f).is_some() => without_modifier(c),
            _ => f,
        },
        (f, None) => f,
    };
    Some(ExprShape {
        name: alloc::string::String::from("nullif"),
        ty,
        nullable: true,
    })
}

/// Whether `e` is a call that answers one of its arguments unchanged.
pub(crate) fn passes_through(e: &Expr) -> bool {
    matches!(e, Expr::FunctionCall { name, .. }
        if ["coalesce", "greatest", "least", "nullif"].iter().any(|n| name.eq_ignore_ascii_case(n)))
}

/// The type a value of sibling `inputs` (in PostgreSQL's order) is coerced
/// to at run time, `None` where nothing changes. Among string types only a
/// char value changes, losing its trailing blanks, when the result is
/// another string type.
pub(crate) fn runtime<'e>(
    inputs: impl Iterator<Item = &'e Expr> + Clone,
    schema_cols: &[ColumnSchema],
) -> Option<DataType> {
    let describe = |e: &Expr| super::describe_expr(e, schema_cols).map(|s| s.ty);
    let typed: Vec<DataType> = inputs
        .clone()
        .filter(|e| !untyped(e))
        .filter_map(describe)
        .collect();
    if !typed.is_empty() && typed.iter().all(|t| string(*t)) {
        let to = resolved(&typed)?;
        let char = |t: &DataType| matches!(t, DataType::Char(_));
        return (!char(&to) && typed.iter().any(char)).then_some(to);
    }
    let all: Vec<DataType> = inputs.filter_map(describe).collect();
    super::common_type(&all)
}

/// The time precision a CASE or a call of the conditional family keeps:
/// its inputs', when every one has the same (`timestamp(0)` from columns
/// of that type); none where any input is untyped or of another. A cast
/// keeps the precision it names (`::interval(1)`, `::time(3)`).
pub(crate) fn time_precision(e: &Expr, cols: &[ColumnSchema]) -> Option<u8> {
    uniform(e, &|e| match e {
        Expr::Column(c) => super::columns::column(cols, c)?.time_precision,
        Expr::Cast {
            target: spg_sql::ast::CastTarget::Named(n),
            ..
        } => IntervalTypmod::from_type_name(n)
            .map_or_else(|| crate::eval::cast::temporal_typmod(n), |t| t.precision),
        _ => None,
    })
}

/// The fields an interval expression keeps, by the same rule.
pub(crate) fn interval_fields(e: &Expr, cols: &[ColumnSchema]) -> Option<IntervalFields> {
    uniform(e, &|e| match e {
        Expr::Column(c) => super::columns::column(cols, c)?.interval_fields,
        Expr::Cast {
            target: spg_sql::ast::CastTarget::Named(n),
            ..
        } => IntervalTypmod::from_type_name(n)?.fields,
        _ => None,
    })
}

/// What `leaf` says of `e`, or of every input of a CASE or a call of the
/// conditional family when they all say the same.
fn uniform<T: Copy + PartialEq>(e: &Expr, leaf: &dyn Fn(&Expr) -> Option<T>) -> Option<T> {
    let inputs: Vec<&Expr> = match e {
        Expr::Case {
            branches,
            else_branch,
            ..
        } => {
            let mut v: Vec<&Expr> = branches.iter().map(|(_, t)| t).collect();
            v.push(else_branch.as_deref().unwrap_or(&NULL));
            v
        }
        Expr::FunctionCall { args, .. } if passes_through(e) => args.iter().collect(),
        _ => return leaf(e),
    };
    let mut each = inputs.into_iter().map(|i| uniform(i, leaf));
    let first = each.next()??;
    each.all(|p| p == Some(first)).then_some(first)
}

/// An array built from `items` as the type its elements resolve to where
/// the value cannot tell: a `name[]` holds text, as a name does.
pub(crate) fn upgrade_name_array(
    v: spg_storage::Value<'static>,
    items: &[Expr],
    cols: &[ColumnSchema],
) -> spg_storage::Value<'static> {
    let spg_storage::Value::TextArray(xs) = &v else {
        return v;
    };
    let types: Vec<DataType> = (items.iter())
        .filter(|e| !untyped(e))
        .filter_map(|e| super::describe_expr(e, cols).map(|s| s.ty))
        .collect();
    // the element types kept as text that a text array cannot tell apart
    let elem = match resolved(&types) {
        Some(t @ (DataType::Name | DataType::Vector { .. } | DataType::Hstore)) => {
            spg_storage::ArrayElem::of_scalar(t)
        }
        _ => None,
    };
    let Some(elem) = elem else {
        return v;
    };
    let items = xs
        .iter()
        .map(|x| x.as_ref().map(|s| alloc::string::String::from(&**s)));
    crate::elem_arrays::from_items(elem, items.collect()).unwrap_or(v)
}
