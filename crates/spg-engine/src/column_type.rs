//! A column's declared type: resolving a name the parser could not (an
//! enum, a domain, a composite type) and `ALTER COLUMN … TYPE`.

mod alter;
pub(crate) mod anon_record;
pub(crate) mod type_names;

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
                return self.undeclarable_type(col, &written);
            };
            self.acl_require_usage(&key)?;
            col.ty = if col.ty == DataType::TextArray {
                DataType::TextArray
            } else {
                DataType::Jsonb
            };
            col.user_composite_type = Some(key);
            return Ok(());
        };
        // a built-in's name written with a schema, bound to that schema's type
        if !matches!(col.ty, DataType::Text | DataType::TextArray) {
            col.ty = DataType::Text;
        }
        self.acl_require_usage(&name)?;
        self.require_type_usage(&name)?;
        let array = col.ty == DataType::TextArray;
        if cat.enum_types().contains_key(&name) {
            // 8.0.3 — a string default on an enum column is a constant
            // of the ENUM (PG 18.6: `'ok'::mood`). It was deparsed
            // before the column's type was known, as the text
            // placeholder's `'ok'::text`, and a dump restored that.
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
            if !dom.nullable {
                col.nullable = false;
            }
            // v7.39 (round 259) — two DEFAULT problems on a domain
            // column, both because the column was typed Text (the
            // parser's placeholder for an unknown type name) while its
            // DEFAULT was being resolved, and only re-typed here:
            //   * a COLUMN-level default failed to coerce and the
            //     whole CREATE TABLE errored ("type mismatch") — a
            //     hard failure on valid SQL;
            //   * the DOMAIN's own default was never adopted, so an
            //     omitted column landed NULL where PG gives the
            //     domain default (probed: 42, and a column default
            //     of 7 overrides it).
            if let Some(d) = col.default.take() {
                col.default = Some(crate::conversions::coerce_value(
                    d, base_type, &col.name, 0,
                )?);
            } else if let Some(src) = dom_default {
                let expr = spg_sql::parser::parse_expression(&src).map_err(|e| {
                    EngineError::Storage(spg_storage::StorageError::Corrupt(alloc::format!(
                        "domain default {src:?} failed to re-parse: {e:?}"
                    )))
                })?;
                let empty: alloc::vec::Vec<spg_storage::ColumnSchema> = alloc::vec::Vec::new();
                let ctx = crate::eval::EvalContext::new(&empty, None);
                let row = spg_storage::Row {
                    values: alloc::vec::Vec::new(),
                };
                let v = crate::eval::eval_expr(&expr, &row, &ctx).map_err(EngineError::Eval)?;
                // a row type's default takes that type's field names
                let comp =
                    (col.user_composite_type.as_ref()).and_then(|c| cat.composite_types().get(c));
                let v = match comp {
                    Some(def) => {
                        crate::eval::apply_composite_cast_pub(v.into_owned(), def, Some(cat))
                            .map_err(EngineError::Eval)?
                    }
                    None => v,
                };
                col.default = Some(crate::conversions::coerce_value(
                    v, base_type, &col.name, 0,
                )?);
            }
            return Ok(());
        }
        // v7.37.42-T2 ζ-B — composite type bound to a column.
        // Stored as JSONB at the storage tier (positional + named
        // field access via JSONB path operators is the canonical
        // PG-compatible surface until Value::Composite lands).
        // The composite identity stays in `catalog.composite_types`
        // for introspection / DROP TYPE / column-type-DDL
        // round-trip.
        if cat.composite_types().contains_key(&name) {
            // v7.39 (read01 round 56) — the on-disk form stays JSONB, but
            // the column now RECORDS which composite type it holds. The
            // engine rehydrates the stored JSON into a Value::Composite on
            // read, so field access / ROW comparison / ordering / the
            // canonical `(2,b)` text form all work — every one of those was
            // already implemented on Value::Composite; the column simply
            // never remembered its type.
            col.ty = if array {
                DataType::TextArray
            } else {
                DataType::Jsonb
            };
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
        if let Some(pseudo) = crate::conversions::pseudo_type(&name) {
            return Err(EngineError::Unsupported(alloc::format!(
                "column \"{}\" has pseudo-type {pseudo}",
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
    let mut out = ProjectedUserType {
        record_fields: anon_record::fields(cat, expr, columns),
        ..ProjectedUserType::default()
    };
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
    let (Some(cat), Some(name)) = (cat, crate::eval::expr_enum_type_name_pub(expr, columns)) else {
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
    } else {
        out.stored_as = text_array.or(Some(spg_storage::DataType::Jsonb));
        out.composite_type = Some(key);
    }
    out
}

/// A default as `pg_get_expr` writes it under the session's search path:
/// a cast to a type made here at its end names that type bare where the
/// path finds that very type, else with its schema. Stored, the default
/// names the type as it was found when the column was made.
pub(crate) fn default_for_path<'t>(
    cat: &spg_storage::Catalog,
    _col: &ColumnSchema,
    txt: &'t str,
) -> alloc::borrow::Cow<'t, str> {
    use spg_sql::namespace::{bare_of, schema_of, written_key_from_text};
    let Some((literal, named)) = txt.rsplit_once("::") else {
        return alloc::borrow::Cow::Borrowed(txt);
    };
    if let Some(shown) = crate::system_catalog::extension_types::shown_for_written(cat, named) {
        return alloc::borrow::Cow::Owned(alloc::format!("{literal}::{shown}"));
    }
    let key = written_key_from_text(named);
    let made = cat.enum_types().contains_key(&key)
        || cat.domain_types().contains_key(&key)
        || cat.composite_types().contains_key(&key);
    if !made || named.contains(['(', ')', ' ', '[']) {
        return alloc::borrow::Cow::Borrowed(txt);
    }
    let q = crate::eval::strings::pg_quote_ident;
    let bare = bare_of(&key);
    let reached = crate::conversions::regtype_name_to_oid(bare).is_none()
        && cat.user_type_key(bare).as_deref() == Some(key.as_str());
    alloc::borrow::Cow::Owned(if reached {
        alloc::format!("{literal}::{}", q(bare))
    } else {
        alloc::format!("{literal}::{}.{}", q(schema_of(&key)), q(bare))
    })
}
