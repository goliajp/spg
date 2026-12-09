//! Row types a PL/pgSQL variable or result may have: a composite type, or
//! a table's columns (`t`, `t%ROWTYPE`).

use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::Value;

/// `v` cast to `declared` when that names a composite type.
pub(crate) fn as_composite(
    cat: &spg_storage::Catalog,
    declared: &str,
    v: Value<'static>,
) -> Option<Result<Value<'static>, crate::eval::EvalError>> {
    let comp = stored_row_type(cat, declared)?;
    Some(crate::eval::apply_composite_cast_pub(v, &comp, Some(cat)))
}

/// A type name without `%ROWTYPE`, which names a table's row type.
pub(crate) fn row_type_name(ty: &str) -> &str {
    let ty = ty.trim();
    let n = ty.len().saturating_sub("%rowtype".len());
    match ty.get(n..) {
        Some(tail) if tail.eq_ignore_ascii_case("%rowtype") => ty[..n].trim_end(),
        _ => ty,
    }
}

/// The row type `ty` names: a composite type, or a table's columns.
pub(crate) fn row_type(cat: &spg_storage::Catalog, ty: &str) -> Option<spg_storage::CompositeDef> {
    let ty = row_type_name(ty);
    if let Some((key, false)) = crate::user_type_arrays::resolve_type_name(cat, ty)
        && let Some(comp) = cat.composite_types().get(&key)
    {
        return Some(comp.clone());
    }
    if crate::conversions::type_name_to_data_type(ty).is_some() {
        return None;
    }
    relation_row_type(cat, ty)
}

/// The row type a signature keeps as `stored`: its key, a bare name being
/// public's relation even where a temporary one of that name is on the path.
pub(crate) fn stored_row_type(
    cat: &spg_storage::Catalog,
    stored: &str,
) -> Option<spg_storage::CompositeDef> {
    let ty = row_type_name(stored);
    if let Some((key, false)) = crate::user_type_arrays::resolve_stored_type(cat, ty)
        && let Some(comp) = cat.composite_types().get(&key)
    {
        return Some(comp.clone());
    }
    if crate::conversions::type_name_to_data_type(ty).is_some() {
        return None;
    }
    keyed_row_type(cat, ty)
}

/// Whether bare `name` reaches a temporary table that hides public's of
/// its name: a signature keeps that one as `pg_temp.name`, since a bare
/// name there is read as public's.
pub(crate) fn hides_public(cat: &spg_storage::Catalog, name: &str) -> bool {
    !name.contains('.')
        && cat.get_written(name, true).is_some()
        && (cat.get(name)).is_some_and(|t| t.schema().name.starts_with("__spg_temp_"))
}

/// A relation's row type by its key, which no search path redirects.
fn keyed_row_type(cat: &spg_storage::Catalog, key: &str) -> Option<spg_storage::CompositeDef> {
    match cat.get_written(key, true) {
        Some(t) => Some(of_columns(key, &t.schema().columns)),
        None => relation_row_type(cat, key),
    }
}

fn of_columns(name: &str, cols: &[spg_storage::ColumnSchema]) -> spg_storage::CompositeDef {
    spg_storage::CompositeDef {
        name: String::from(name),
        fields: cols.iter().map(|c| (c.name.clone(), c.ty)).collect(),
        field_user_types: cols.iter().map(|c| c.user_composite_type.clone()).collect(),
        field_collations: cols.iter().map(|c| c.collation_name.clone()).collect(),
        field_ndims: cols.iter().map(|c| c.array_ndims).collect(),
        // a release before 9.2.0 fitted a value of a row type to no modifier
        field_typmods: if crate::replay_mode::older_release() {
            alloc::vec![-1; cols.len()]
        } else {
            cols.iter()
                .map(crate::system_catalog::column_atttypmod)
                .collect()
        },
    }
}

/// The fields of the composite type or relation row type with key `key`.
pub(crate) fn composite_def<'c>(
    cat: &'c spg_storage::Catalog,
    key: &str,
) -> Option<alloc::borrow::Cow<'c, spg_storage::CompositeDef>> {
    match cat.composite_types().get(key) {
        Some(def) => Some(alloc::borrow::Cow::Borrowed(def)),
        None => relation_row_type(cat, key).map(alloc::borrow::Cow::Owned),
    }
}

/// The key of the table or view a signature names `schema.name`, whose row
/// type it stands for.
pub(crate) fn qualified_relation_key(cat: &spg_storage::Catalog, written: &str) -> Option<String> {
    let key = spg_sql::namespace::key_from_text(written);
    (written.contains('.') && (cat.get_written(&key, true).is_some() || cat.view(&key).is_some()))
        .then_some(key)
}

fn relation_row_type(cat: &spg_storage::Catalog, ty: &str) -> Option<spg_storage::CompositeDef> {
    // a signature names a relation outside the search path `schema.name`
    use spg_sql::namespace::{bare_of, is_qualified, qualified_key, schema_of};
    // a key written with its schema (`public\0t`), held under the stored key
    let keyed = if is_qualified(ty) {
        qualified_key(schema_of(ty), bare_of(ty))
    } else {
        spg_sql::namespace::key_from_text(ty)
    };
    let (ty, found) = if ty.contains('.') || is_qualified(ty) {
        (keyed.as_str(), cat.get_written(&keyed, true))
    } else {
        (ty, cat.get(ty))
    };
    let Some(t) = found else {
        // a system catalog's row type is its own columns, not the system ones served beside them
        if cat.view(ty).is_none() {
            let cols = crate::system_catalog::catalog_relation_columns(ty, cat)?;
            let system = crate::select::synthetic_system_positions(&cols);
            let own: Vec<_> = cols
                .into_iter()
                .zip(system)
                .filter(|(_, s)| !s)
                .map(|(c, _)| c)
                .collect();
            return Some(of_columns(ty, &own));
        }
        // a view's row type is its output columns
        let cols = crate::describe::describe_view_columns(cat, ty);
        return Some(of_columns(ty, &cols));
    };
    Some(of_columns(ty, &t.schema().columns))
}

/// Hidden declarations naming the fields of each composite type or table
/// a variable of `body` is declared as, which the interpreter has no
/// catalog to look up.
pub(crate) fn composite_types(
    cat: &spg_storage::Catalog,
    body: &spg_sql::ast::PlPgSqlBlock,
) -> Vec<spg_sql::ast::PlPgSqlDeclare> {
    use spg_sql::ast::{FunctionArgType, Literal, PlPgSqlDeclare, PlPgSqlStmtKind};
    let declared = core::cell::RefCell::new(
        body.declarations
            .iter()
            .map(|d| d.ty.clone())
            .collect::<Vec<_>>(),
    );
    crate::writing_calls::block_any(body, &|k| {
        if let PlPgSqlStmtKind::Block(b) = k {
            declared
                .borrow_mut()
                .extend(b.declarations.iter().map(|d| d.ty.clone()));
        }
        false
    });
    let mut out: Vec<PlPgSqlDeclare> = Vec::new();
    let text = |name: String, text: String| PlPgSqlDeclare {
        name,
        ty: FunctionArgType::Raw("text".into()),
        default: Some(spg_sql::ast::Expr::Literal(Literal::String(text))),
        constant: false,
        not_null: false,
        collation: None,
        line: 0,
        default_text: None,
    };
    for ty in declared.into_inner() {
        let ty = match ty {
            FunctionArgType::Typed(t) => alloc::format!("{t}"),
            FunctionArgType::Raw(r) => r,
        };
        let type_key = super::records::type_key(&ty);
        let key = crate::record_array::source::named_row_type(cat, row_type_name(&ty));
        if let Some(key) = key.filter(|_| out.iter().all(|d| d.name != type_key)) {
            out.push(text(type_key, key));
        }
        let name = super::records::composite_key(&ty);
        let Some(comp) =
            crate::plpgsql::row_type(cat, &ty).filter(|_| out.iter().all(|d| d.name != name))
        else {
            continue;
        };
        let fields: Vec<String> = comp
            .fields
            .iter()
            .enumerate()
            .map(|(i, (n, t))| match comp.field_user_types.get(i) {
                // a field of a row type names it after a marker no type name starts with
                Some(Some(key)) => {
                    alloc::format!("{} {}{key}", n.to_ascii_lowercase(), super::records::ROW_OF)
                }
                // the field's modifier after a tab, for an assignment to fit to
                _ => alloc::format!(
                    "{} {}\t{}",
                    n.to_ascii_lowercase(),
                    crate::conversions::pg_type_name_for_error(*t),
                    crate::system_catalog::field_atttypmod(&comp, i)
                ),
            })
            .collect();
        out.push(text(name, fields.join("\n")));
    }
    out
}
