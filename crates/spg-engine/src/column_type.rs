//! A column's declared type: resolving a name the parser could not (an
//! enum, a domain, a composite type) and `ALTER COLUMN … TYPE`.

mod alter;
pub(crate) mod anon_record;
mod retype_checks;
mod routine_rows;
mod subquery_enum;
pub(crate) mod type_names;
mod vector_literals;

use alloc::string::String;

use spg_sql::ast::Expr;
use spg_storage::{ColumnSchema, DataType, StorageError, Value};

use crate::{Engine, EngineError, coerce_value, column_type_to_data_type, eval};

impl Engine {
    /// A column declared with a type the parser could not name — an enum,
    /// a domain, a composite type or no type at all — arrives as a text
    /// placeholder carrying the name. Every statement that declares a
    /// column's type resolves it here, so none can store the placeholder.
    pub(crate) fn resolve_declared_type(&self, col: &mut ColumnSchema) -> Result<(), EngineError> {
        let Some(written) = col.user_enum_type.take() else {
            return self.require_columns_type_usage(core::slice::from_ref(col));
        };
        let cat = self.active_catalog();
        let Some(name) = cat.user_type_key(&written) else {
            // a table's or view's row type, held as a composite type's rows
            let Some(key) = crate::system_catalog::row_types::row_type_key(cat, &written) else {
                // an extension's type written with the schema it was installed in
                let placeholder = matches!(col.ty, DataType::Text | DataType::TextArray);
                if !placeholder
                    && spg_sql::namespace::is_qualified(&written)
                    && spg_sql::namespace::is_extension_type(spg_sql::namespace::bare_of(&written))
                {
                    return self.require_columns_type_usage(core::slice::from_ref(col));
                }
                // a built-in with no column spelling (`pg_lsn`, `tid[]`), its default read as text
                let builtin = crate::conversions::type_name_to_data_type(&written);
                let declared = match col.ty {
                    DataType::Text => builtin,
                    DataType::TextArray => builtin.and_then(spg_storage::ArrayElem::array_of),
                    _ => None,
                };
                if let Some(ty) = declared {
                    col.default_text =
                        (col.default_text.take()).map(|t| crate::default_text::retyped(t, ty));
                    col.ty = ty;
                    return self.require_columns_type_usage(core::slice::from_ref(col));
                }
                return self.undeclarable_type(col, &written);
            };
            self.acl_require_usage(&key)?;
            col.ty = if col.ty == DataType::TextArray {
                DataType::TextArray
            } else {
                DataType::Jsonb
            };
            crate::default_text::row_default::retype(col, cat, &key);
            col.user_composite_type = Some(key);
            return Ok(());
        };
        // a built-in's name written with a schema, bound to that schema's type
        let array = crate::conversions::array_element_type(col.ty).is_some();
        col.ty = [DataType::Text, DataType::TextArray][usize::from(array)];
        self.acl_require_usage(&name)?;
        self.require_type_usage(&name)?;
        if cat.enum_types().contains_key(&name) {
            // a string default on an enum column is the enum's (PG 18.6: `'ok'::mood`),
            // not the text placeholder's it was deparsed as
            if let Some(text) = &col.default_text
                && text.starts_with('\'')
                && let Some(literal) = text.strip_suffix("::text")
            {
                col.default_text = Some(alloc::format!(
                    "{literal}::{}",
                    spg_sql::namespace::display_key(&name)
                ));
            }
            col.user_enum_type = Some(name);
            return Ok(());
        }
        if let Some(declared) = crate::ddl::range_type::declare_column(cat, col, &name, array) {
            return declared;
        }
        if let Some(dom) = cat.domain_types().get(&name) {
            // a domain over a row type holds that type's rows
            col.user_composite_type = cat.domain_composite_base(&name).map(String::from);
            col.user_domain_type = Some(name);
            if array {
                col.ty = crate::user_type_arrays::array_of(dom.base_type).ok_or_else(|| {
                    EngineError::Unsupported(alloc::format!(
                        "arrays of domain {} are not supported",
                        spg_sql::namespace::display_key(&written)
                    ))
                })?;
                return Ok(());
            }
            let base_type = dom.base_type;
            let dom_default = dom.default.clone();
            col.ty = base_type;
            // a value is sized and rounded as the domain's type says
            (col.time_precision, col.interval_fields) = (dom.time_precision, dom.interval_fields);
            col.elem_len = dom.elem_len;
            // the column was text while its DEFAULT was read: a column
            // default is coerced now, else the domain's own default applies
            if let Some(d) = col.default.take() {
                col.default = Some(crate::conversions::coerce_value(
                    d, base_type, &col.name, 0,
                )?);
            } else if let Some(src) = dom_default.filter(|_| col.runtime_default.is_none()) {
                crate::domain_defaults::take(col, &src, base_type, cat)?;
            }
            return Ok(());
        }
        // a composite column is stored as JSONB; the type stays in the catalog
        if cat.composite_types().contains_key(&name) {
            // stored as JSONB, the column records its type, so a read rebuilds
            // the Value::Composite field access, comparison and `(2,b)` text need
            col.ty = if array {
                DataType::TextArray
            } else {
                DataType::Jsonb
            };
            crate::default_text::row_default::retype(col, cat, &name);
            col.user_composite_type = Some(name.clone());
            return Ok(());
        }
        self.undeclarable_type(col, &name)
    }

    /// Why a column cannot be declared with `written`: a pseudo-type, or
    /// no type of that name at all.
    fn undeclarable_type(&self, col: &ColumnSchema, written: &str) -> Result<(), EngineError> {
        let mut name = spg_sql::namespace::display_key(written);
        if spg_sql::namespace::is_qualified(written) {
            let schema = spg_sql::namespace::schema_of(written);
            if !self.active_catalog().schema_exists(schema) {
                return Err(EngineError::Unsupported(alloc::format!(
                    "schema \"{schema}\" does not exist"
                )));
            }
        }
        // v7.38.19 — a PSEUDO-type is a different refusal. The name
        // exists; it just cannot hold a value, which PG reports as an
        // INVALID TABLE DEFINITION (42P16) naming the column rather
        // than an undefined type (42704) naming the type.
        // of the pseudo-types' arrays PG reports `record[]` and `cstring`; another's is no type
        let array = crate::conversions::array_element_type(col.ty).is_some();
        if let Some(pseudo) = crate::conversions::pseudo_type(&name)
            && (!array || matches!(pseudo, "record" | "cstring"))
        {
            let shown = if array && pseudo == "record" {
                "record[]"
            } else {
                pseudo
            };
            return Err(EngineError::Unsupported(alloc::format!(
                "column \"{}\" has pseudo-type {shown}",
                col.name
            )));
        }
        if crate::conversions::array_element_type(col.ty).is_some() {
            name.push_str("[]");
        }
        Err(EngineError::Unsupported(alloc::format!(
            "type \"{name}\" does not exist"
        )))
    }
}

/// The user type a projected expression yields, in the slot of its kind,
/// and the type its values are stored as when that is not the expression's
/// own (a domain's base type, a composite's JSONB).
#[derive(Default)]
pub(crate) struct ProjectedUserType {
    pub(crate) enum_type: Option<String>,
    pub(crate) domain_type: Option<String>,
    pub(crate) composite_type: Option<String>,
    pub(crate) range_type: Option<String>,
    pub(crate) stored_as: Option<spg_storage::DataType>,
    pub(crate) record_fields: Option<alloc::vec::Vec<(u32, spg_storage::DataType)>>,
}

/// [`ProjectedUserType`] for `expr`: a cast to a user type, or a column or
/// expression that carries one, named by the catalog's key for it.
pub(crate) fn projected_user_type(
    cat: Option<&spg_storage::Catalog>,
    expr: &spg_sql::ast::Expr,
    columns: &[ColumnSchema],
) -> ProjectedUserType {
    let mut out = ProjectedUserType::default();
    if anon_record::told(&mut out, cat, expr, columns) || subquery_enum::told(&mut out, cat, expr) {
        return out;
    }
    // a column keeps its own storage, an array of the type among them
    let own = match expr {
        spg_sql::ast::Expr::Column(c) => columns.iter().find(|col| col.name == c.name),
        _ => None,
    };
    if let Some(col) = own
        && let Some(key) = col.user_composite_type.clone()
    {
        out.stored_as = Some(col.ty);
        out.composite_type = Some(key);
        return out;
    }
    if let Some((key, ty)) = cat.and_then(|c| crate::range_user::projected(expr, columns, c)) {
        (out.range_type, out.stored_as) = (Some(key), Some(ty));
        return out;
    }
    match cat.and_then(|c| routine_rows::row_of(c, expr)) {
        Some(routine_rows::RowOf::Typed(key)) => {
            out.stored_as = Some(DataType::Jsonb);
            out.composite_type = Some(key);
            return out;
        }
        Some(routine_rows::RowOf::Record(fields)) => {
            out.record_fields = Some(fields);
            return out;
        }
        None => {}
    }
    // `ARRAY[m]` of an enum's values is an array of the enum
    let element = match expr {
        spg_sql::ast::Expr::Array(items) => {
            (items.iter()).find_map(|i| crate::eval::expr_enum_type_name_pub(i, columns))
        }
        _ => None,
    };
    let named = element.or_else(|| crate::eval::expr_enum_type_name_pub(expr, columns));
    let (Some(cat), Some(name)) = (cat, named) else {
        return out;
    };
    let holds = |k: &str| {
        cat.enum_types().contains_key(k)
            || cat.domain_types().contains_key(k)
            || cat.composite_types().contains_key(k)
    };
    let find = |n: &str| {
        if holds(n) {
            Some(String::from(spg_storage::stored_type_key(n)))
        } else {
            cat.user_type_key(n)
        }
    };
    // a cast to an array of a user type: stored as its columns are
    let (key, array) = match (find(name), name.strip_suffix("_array")) {
        (Some(k), _) => (k, false),
        (None, Some(stem)) => match find(stem) {
            Some(k) => (k, true),
            None => return out,
        },
        (None, None) => return out,
    };
    // `coalesce(d, NULL)` of a domain over an enum is of the enum
    let key = crate::eval::enum_calls::arms_type(expr, key, columns, cat);
    let text_array = array.then_some(spg_storage::DataType::TextArray);
    if cat.enum_types().contains_key(&key) {
        out.stored_as = text_array;
        out.enum_type = Some(key);
    } else if let Some(d) = cat.domain_types().get(&key) {
        out.stored_as = if array {
            crate::user_type_arrays::array_of(d.base_type)
        } else {
            Some(own.map_or(d.base_type, |c| c.ty))
        };
        out.domain_type = Some(key);
    } else if let Some((_, ty)) = crate::range_user::stored(cat, &key) {
        let listed = array
            .then(|| spg_storage::ArrayElem::of_scalar(ty).map(spg_storage::DataType::ElemArray));
        out.stored_as = Some(own.map_or(listed.flatten().unwrap_or(ty), |c| c.ty));
        out.range_type = Some(key);
    } else {
        out.stored_as = text_array.or(Some(spg_storage::DataType::Jsonb));
        out.composite_type = Some(key);
    }
    out
}

/// A relation's columns may not be of an anonymous row type: PostgreSQL
/// 18.6 refuses a view's, a materialized view's or a CREATE TABLE AS
/// column `ROW(1, 2)` makes (42P16 `column "r" has pseudo-type record`).
pub(crate) fn refuse_record_columns(cols: &[ColumnSchema]) -> Result<(), EngineError> {
    match cols
        .iter()
        .find(|c| c.record_fields.is_some() && c.user_composite_type.is_none())
    {
        Some(c) => {
            let array = crate::conversions::array_element_type(c.ty).map_or("", |_| "[]");
            Err(EngineError::Unsupported(alloc::format!(
                "column \"{}\" has pseudo-type record{array}",
                c.name
            )))
        }
        None => Ok(()),
    }
}
