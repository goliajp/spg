//! The types a statement's parameters take from where they stand, as
//! PostgreSQL deduces them for a ParameterDescription: the first context
//! that types a parameter fixes it.

use alloc::vec::Vec;

use spg_sql::ast::{BinOp, CastTarget, Expr, SelectStatement, Statement};
use spg_storage::{Catalog, ColumnSchema, DataType, OidClass};

use super::{Typing, walk_expr, walk_select};

/// Each parameter's type oid, `$1` first; 0 where nothing types it.
pub(super) fn deduce(stmt: &Statement, cat: &Catalog, n: usize) -> Vec<u32> {
    let mut oids = alloc::vec![0u32; n];
    let mut mark = |p: u16, oid: Option<u32>| {
        if let (Some(slot), Some(oid)) = (oids.get_mut(usize::from(p).wrapping_sub(1)), oid)
            && *slot == 0
        {
            *slot = oid;
        }
    };
    match stmt {
        Statement::Select(s) => select(s, cat, &mut mark),
        Statement::Insert(ins) => {
            let Some(t) = cat.get(&ins.table) else {
                return oids;
            };
            let cols = &t.schema().columns;
            let target = |i: usize| match &ins.columns {
                Some(names) if !names.is_empty() => names
                    .get(i)
                    .and_then(|n| cols.iter().find(|c| c.name.eq_ignore_ascii_case(n))),
                _ => cols.get(i),
            };
            for row in &ins.rows {
                for (i, e) in row.iter().enumerate() {
                    if let (Expr::Placeholder(p), Some(c)) = (e, target(i)) {
                        mark(*p, Some(column_oid(cat, c, true)));
                    }
                    walk_expr(e, &mut |e| context(e, cols, cat, &mut mark));
                }
            }
        }
        Statement::Update(u) => {
            let Some(t) = cat.get(&u.table) else {
                return oids;
            };
            let cols = &t.schema().columns;
            for (name, e) in &u.assignments {
                if let Expr::Placeholder(p) = e
                    && let Some(c) = cols.iter().find(|c| c.name.eq_ignore_ascii_case(name))
                {
                    mark(*p, Some(column_oid(cat, c, true)));
                }
                walk_expr(e, &mut |e| context(e, cols, cat, &mut mark));
            }
            if let Some(w) = &u.where_ {
                walk_expr(w, &mut |e| context(e, cols, cat, &mut mark));
            }
        }
        Statement::Delete(d) => {
            let (Some(t), Some(w)) = (cat.get(&d.table), &d.where_) else {
                return oids;
            };
            walk_expr(w, &mut |e| context(e, &t.schema().columns, cat, &mut mark));
        }
        _ => {}
    }
    oids
}

fn select(s: &SelectStatement, cat: &Catalog, mark: &mut impl FnMut(u16, Option<u32>)) {
    if let Some((ns, _)) = super::from_namespace(s, cat, Typing::Static, &[], 0) {
        walk_select(s, &mut |e| context(e, &ns, cat, mark));
    }
}

/// Each parameter of `s` as a built-in type, `$1` first; `None` where it
/// is untyped or of a type made here.
pub(crate) fn select_data_types(s: &SelectStatement, cat: &Catalog) -> Vec<Option<DataType>> {
    let mut types: Vec<Option<DataType>> = Vec::new();
    walk_select(s, &mut |e| {
        if let Expr::Placeholder(p) = e
            && types.len() < usize::from(*p)
        {
            types.resize(usize::from(*p), None);
        }
    });
    // at Execute the parameters are already values: nothing to deduce
    if types.is_empty() {
        return types;
    }
    select(s, cat, &mut |p, oid| {
        let ty = oid
            .and_then(|o| crate::conversions::regtype_oid_to_name(i64::from(o)))
            .and_then(crate::conversions::type_name_to_data_type);
        if let Some(slot) = types.get_mut(usize::from(p).wrapping_sub(1))
            && slot.is_none()
        {
            *slot = ty;
        }
    });
    types
}

/// What `e` says of a parameter it holds directly.
fn context(e: &Expr, ns: &[ColumnSchema], cat: &Catalog, mark: &mut impl FnMut(u16, Option<u32>)) {
    match e {
        Expr::Cast { expr, .. } => {
            if let Expr::Placeholder(p) = expr.as_ref() {
                mark(*p, oid_of(e, ns, cat));
            }
        }
        Expr::Binary { lhs, op, rhs } if same_type_both_sides(op) => {
            match (lhs.as_ref(), rhs.as_ref()) {
                (Expr::Placeholder(_), Expr::Placeholder(_)) => {}
                (Expr::Placeholder(p), other) | (other, Expr::Placeholder(p)) => {
                    // a composite compares as `record = record`
                    let oid = oid_of(other, ns, cat);
                    let composite = oid
                        .and_then(|o| cat.object_for_oid(OidClass::Type, o))
                        .is_some_and(|k| {
                            cat.composite_types().contains_key(k) || cat.get(k).is_some()
                        });
                    mark(
                        *p,
                        if composite
                            && !matches!(
                                op,
                                BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div | BinOp::Mod
                            )
                        {
                            Some(crate::column_type::anon_record::RECORD)
                        } else {
                            oid
                        },
                    );
                }
                _ => {}
            }
        }
        Expr::AnyAll { expr, array, .. } => {
            if let Expr::Placeholder(p) = array.as_ref() {
                mark(*p, oid_of(expr, ns, cat).and_then(|o| array_of(cat, o)));
            }
        }
        // the arms of a CASE, and the arguments of the functions that
        // unify theirs, share one type
        Expr::Case {
            branches,
            else_branch,
            ..
        } => {
            let arms = branches
                .iter()
                .map(|(_, t)| t)
                .chain(else_branch.as_deref());
            unify(arms.collect(), ns, cat, mark);
        }
        Expr::FunctionCall { name, args, .. }
            if matches!(
                name.to_ascii_lowercase().as_str(),
                "coalesce" | "greatest" | "least" | "nullif"
            ) =>
        {
            unify(args.iter().collect(), ns, cat, mark);
        }
        Expr::FunctionCall { args, .. } => {
            for (i, arg) in args.iter().enumerate() {
                if let Expr::Placeholder(p) = arg {
                    mark(*p, super::series::parameter_oid(e, i, ns, cat));
                }
            }
        }
        Expr::InList { expr, list, .. } => {
            for item in list {
                if let Expr::Placeholder(p) = item {
                    mark(*p, oid_of(expr, ns, cat));
                }
            }
        }
        _ => {}
    }
}

/// Each parameter among `exprs` takes the type of the first that has one.
fn unify(
    exprs: Vec<&Expr>,
    ns: &[ColumnSchema],
    cat: &Catalog,
    mark: &mut impl FnMut(u16, Option<u32>),
) {
    let typed = exprs
        .iter()
        .filter(|e| {
            !matches!(
                e,
                Expr::Placeholder(_) | Expr::Literal(spg_sql::ast::Literal::Null)
            )
        })
        .find_map(|e| oid_of(e, ns, cat));
    for e in exprs {
        if let Expr::Placeholder(p) = e {
            mark(*p, typed);
        }
    }
}

/// Operators PostgreSQL resolves with both operands of one type when one
/// side is unknown: comparisons and arithmetic.
fn same_type_both_sides(op: &BinOp) -> bool {
    use BinOp as B;
    matches!(
        op,
        B::Eq
            | B::NotEq
            | B::Lt
            | B::LtEq
            | B::Gt
            | B::GtEq
            | B::IsDistinctFrom
            | B::IsNotDistinctFrom
            | B::Add
            | B::Sub
            | B::Mul
            | B::Div
            | B::Mod
            | B::JsonContains
            | B::JsonContainedBy
    )
}

/// The type oid `e` has, a user type's own where it is one.
fn oid_of(e: &Expr, ns: &[ColumnSchema], cat: &Catalog) -> Option<u32> {
    match e {
        Expr::Placeholder(_) => None,
        Expr::Literal(lit) => super::wire_names::literal_wire_oid(lit),
        Expr::Column(c) => {
            let qualified = c
                .qualifier
                .as_deref()
                .map(|q| alloc::format!("{q}.{}", c.name));
            let col = qualified
                .and_then(|q| ns.iter().find(|s| s.name == q))
                .or_else(|| ns.iter().find(|s| s.name == c.name));
            match col {
                Some(col) => Some(column_oid(cat, col, false)),
                None => type_oid(e, ns, cat),
            }
        }
        Expr::Cast {
            target: CastTarget::Named(name),
            ..
        } => {
            let (stem, array) = name
                .strip_suffix("_array")
                .map_or((name.as_str(), false), |s| (s, true));
            let key = cat.user_type_key(stem);
            match key {
                Some(k) if array => cat.array_type_oid(&k),
                Some(k) => cat.oid_of(OidClass::Type, &k),
                None => type_oid(e, ns, cat),
            }
        }
        _ => type_oid(e, ns, cat),
    }
}

fn type_oid(e: &Expr, ns: &[ColumnSchema], cat: &Catalog) -> Option<u32> {
    let ty = super::describe_expr_in(e, ns, Some(cat))?.ty;
    u32::try_from(builtin_or_extension_oid(cat, ty)).ok()
}

/// A column's type oid: its user type's, or its array's. A domain is its
/// own only as an assignment's target; in an expression it is its base.
fn column_oid(cat: &Catalog, c: &ColumnSchema, target: bool) -> u32 {
    let user = crate::user_type_arrays::column_user_type(cat, c)
        .filter(|(k, _)| target || !cat.domain_types().contains_key(*k));
    let oid = match user {
        Some((k, true)) => cat.array_type_oid(k),
        Some((k, false)) => cat.oid_of(OidClass::Type, k),
        None => None,
    };
    oid.unwrap_or_else(|| u32::try_from(builtin_or_extension_oid(cat, c.ty)).unwrap_or(25))
}

/// A type's oid: an extension's in this database, or a built-in's.
fn builtin_or_extension_oid(cat: &Catalog, ty: DataType) -> i64 {
    crate::system_catalog::extension_types::data_type_oid(cat, ty)
        .unwrap_or_else(|| crate::system_catalog::pg_type_oid(ty))
}

/// The array type whose elements are `elem`.
fn array_of(cat: &Catalog, elem: u32) -> Option<u32> {
    if let Some(k) = cat.object_for_oid(OidClass::Type, elem) {
        return cat.array_type_oid(k);
    }
    crate::conversions::array_oid_for_element(i64::from(elem)).and_then(|o| u32::try_from(o).ok())
}
