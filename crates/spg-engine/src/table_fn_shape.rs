//! The columns of the built-in table functions whose shape is fixed, for
//! every place that needs it before a row exists: the FROM path, a LATERAL
//! probe, a Describe, and `(f(x)).*`.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{Expr, SelectItem, TableRef};

use spg_storage::{ColumnSchema, DataType};

use crate::default_text::{user_call_args, user_resolve::Reached};

fn col(name: &str, ty: DataType, nullable: bool) -> ColumnSchema {
    ColumnSchema::new(name, ty, nullable)
}

/// `name`'s columns, lowercase `name`; `None` for any other function.
pub(crate) fn columns(name: &str) -> Option<Vec<ColumnSchema>> {
    use DataType::{BigInt, Bool, Char1, Int, RegClass, Text, TextArray, Timestamptz};
    if let Some(value) = crate::each_table::value_type(name) {
        return Some(crate::each_table::columns(value));
    }
    if let Some(cols) = crate::event_triggers::columns(name) {
        return Some(cols);
    }
    Some(match name {
        EXPANDARRAY => expandarray_columns(DataType::Text),
        "aclexplode" => crate::acl::explode::schema(),
        "pg_options_to_table" => alloc::vec![
            col("option_name", Text, true),
            col("option_value", Text, true),
        ],
        "pg_get_sequence_data" => alloc::vec![
            col("last_value", BigInt, false),
            col("is_called", Bool, false),
        ],
        "pg_partition_tree" => alloc::vec![
            col("relid", RegClass, true),
            col("parentrelid", RegClass, true),
            col("isleaf", Bool, true),
            col("level", Int, true),
        ],
        "pg_partition_ancestors" => alloc::vec![col("relid", RegClass, true)],
        "ts_debug" => alloc::vec![
            col("alias", Text, false),
            col("description", Text, false),
            col("token", Text, false),
            col("dictionaries", TextArray, false),
            col("dictionary", Text, true),
            col("lexemes", TextArray, true),
        ],
        "ts_token_type" => alloc::vec![
            col("tokid", Int, false),
            col("alias", Text, false),
            col("description", Text, false),
        ],
        "ts_parse" => alloc::vec![col("tokid", Int, false), col("token", Text, false)],
        "pg_get_publication_tables" => alloc::vec![
            col("pubid", DataType::Oid, false),
            col("relid", DataType::Oid, false),
            col("attrs", DataType::Int2Vector, false),
            col("qual", DataType::PgNodeTree, true),
        ],
        "pg_get_keywords" => alloc::vec![
            col("word", Text, false),
            col("catcode", Char1, false),
            col("barelabel", Bool, false),
            col("catdesc", Text, false),
            col("baredesc", Text, false),
        ],
        "pg_ls_logicalmapdir" | "pg_ls_logicalsnapdir" | "pg_ls_replslotdir" => alloc::vec![
            col("name", Text, false),
            col("size", BigInt, false),
            col("modification", Timestamptz, false),
        ],
        "pg_show_all_file_settings" => alloc::vec![
            col("sourcefile", Text, true),
            col("sourceline", Int, true),
            col("seqno", Int, true),
            col("name", Text, true),
            col("setting", Text, true),
            col("applied", Bool, true),
            col("error", Text, true),
        ],
        "pg_show_all_settings" => crate::system_catalog::pg_settings_schema(),
        name if let Some(cols) = crate::mirror_fns::columns(name) => cols,
        "pg_walfile_name_offset" => {
            alloc::vec![col("file_name", Text, true), col("file_offset", Int, true),]
        }
        "pg_split_walfile_name" => alloc::vec![
            col(
                "segment_number",
                DataType::Numeric {
                    precision: 0,
                    scale: 0
                },
                true
            ),
            col("timeline_id", BigInt, true),
        ],
        "pg_timezone_names" => crate::system_catalog::pg_timezone_names_schema(),
        "pg_hba_file_rules" => crate::hba_rules::columns(),
        "pg_config" => crate::pg_config_fn::columns(),
        name if let Some(cols) = crate::system_catalog::available_extensions::columns(name) => cols,
        name if let Some(cols) = crate::control_fns::columns(name) => cols,
        _ => return None,
    })
}

/// `information_schema._pg_expandarray` as a call names it; written bare
/// it is no function the default search path reaches.
pub(crate) const EXPANDARRAY: &str = "information_schema\0_pg_expandarray";

fn expandarray_columns(element: DataType) -> Vec<ColumnSchema> {
    alloc::vec![col("x", element, true), col("n", DataType::Int, true)]
}

/// The element type of the array `_pg_expandarray` is given, where `scope`
/// types it.
fn expanded_element(args: &[Expr], scope: &[ColumnSchema]) -> Option<DataType> {
    let array = crate::describe::describe_expr_type(args.first()?, scope)?;
    crate::describe::array_element_type(array)
}

/// [`columns`] of the call `name(args)`, its arguments typed by `scope`:
/// `_pg_expandarray`'s `x` is of its array's element type.
pub(crate) fn call_columns(
    name: &str,
    args: &[Expr],
    scope: &[ColumnSchema],
) -> Option<Vec<ColumnSchema>> {
    if name != EXPANDARRAY {
        return columns(name);
    }
    let element = expanded_element(args, scope).unwrap_or(DataType::Text);
    Some(expandarray_columns(element))
}

/// `_pg_expandarray`'s rows over the array in `given`, its arguments'
/// values: each element and its position counted from 1.
pub(crate) fn expandarray(
    written: &str,
    args: &[Expr],
    given: &[spg_storage::Value<'static>],
) -> Result<(Vec<spg_storage::Row<'static>>, Vec<ColumnSchema>), crate::EngineError> {
    let elems = match given {
        [one] if args.len() == 1 => crate::select::array_value_to_elements(one).ok(),
        _ => None,
    };
    let Some(elems) = elems else {
        let missing = crate::eval::functions::info_schema_helpers::missing(written, given);
        return Err(crate::EngineError::Eval(missing));
    };
    let element = expanded_element(args, &[])
        .or_else(|| elems.iter().find_map(spg_storage::Value::data_type))
        .unwrap_or(DataType::Text);
    let rows = elems
        .into_iter()
        .zip(1..)
        .map(|(x, n)| spg_storage::Row::new(alloc::vec![x, spg_storage::Value::Int(n)]))
        .collect();
    Ok((rows, expandarray_columns(element)))
}

/// Whether `name`, in any case, returns one record, NULL for a NULL argument.
pub(crate) fn strict_record(name: &str) -> bool {
    name.eq_ignore_ascii_case("pg_walfile_name_offset")
        || name.eq_ignore_ascii_case("pg_split_walfile_name")
}

/// Whether `name`, in any case, returns one record, which PG's catalog does
/// not call a set: a predicate may read it (`(pg_get_sequence_data(s)).is_called`).
/// Asked of every function call evaluated, so it does not allocate.
pub(crate) fn one_record(name: &str) -> bool {
    name.eq_ignore_ascii_case("pg_get_sequence_data") || strict_record(name)
}

/// Whether `name` (lowercase) is one of these, each a set in a target list
/// (`pg_get_sequence_data`'s always of one row).
pub(crate) fn returns_set(name: &str) -> bool {
    columns(name).is_some()
}

/// Whether a call written `name` is a set in a target list.
#[must_use]
pub fn is_set_call(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    let call = |n| spg_sql::ast::Expr::FunctionCall {
        syntax: spg_sql::ast::CallSyntax::Written,
        name: name.clone(),
        args: alloc::vec![spg_sql::ast::Expr::Literal(spg_sql::ast::Literal::Null); n],
    };
    returns_set(&name) || (1..=2).any(|n| crate::select::is_top_level_unnest(&call(n)))
}

/// The columns of the record `name(args)` returns: a built-in table
/// function's, the type a populate function's first argument is cast to, a
/// user function's `RETURNS TABLE`, or the composite type it returns (or a
/// set of). `scope` types the columns the arguments read.
pub(crate) fn record_columns(
    name: &str,
    args: &[spg_sql::ast::Expr],
    cat: &spg_storage::Catalog,
    scope: &[ColumnSchema],
) -> Option<Vec<ColumnSchema>> {
    let lower = name.to_ascii_lowercase();
    if let Some(cols) = call_columns(&lower, args, scope) {
        return Some(cols);
    }
    if lower.ends_with("populate_record") || lower.ends_with("populate_recordset") {
        let Some(spg_sql::ast::Expr::Cast {
            target: spg_sql::ast::CastTarget::Named(ty),
            ..
        }) = args.first()
        else {
            return None;
        };
        return composite_columns(ty, cat);
    }
    let returns = called(cat, name, args, scope)?.returns.trim();
    if let Some(cols) = crate::select::returns_table_columns(returns) {
        return Some(cols);
    }
    let ty = match returns.get(..6) {
        Some(head) if head.eq_ignore_ascii_case("SETOF ") => returns[6..].trim(),
        _ => returns,
    };
    composite_columns(ty, cat)
}

/// The user function a call of `name` reaches by the types of its arguments,
/// read against `scope`; the first of the name where they do not tell.
pub(crate) fn called<'c>(
    cat: &'c spg_storage::Catalog,
    name: &str,
    args: &[spg_sql::ast::Expr],
    scope: &[ColumnSchema],
) -> Option<&'c spg_storage::FunctionDef> {
    let all = cat.functions_on_path(name);
    if all.len() > 1
        && let Some((_, Ok(Reached::User(def, _)))) = user_call_args::reach(cat, name, args, scope)
    {
        return Some(def);
    }
    all.first().copied()
}

/// The fields of the composite type or table `ty` names.
fn composite_columns(ty: &str, cat: &spg_storage::Catalog) -> Option<Vec<ColumnSchema>> {
    let key = cat.user_type_key(ty).unwrap_or_else(|| ty.into());
    let def = crate::plpgsql::row_types::composite_def(cat, &key)?;
    Some(def.fields.iter().map(|(f, t)| col(f, *t, true)).collect())
}

/// The call a function item makes, by name and arguments.
pub(crate) fn call(r: &TableRef) -> Option<(String, Vec<Expr>)> {
    if let Some(args) = &r.generate_series_args {
        return Some((String::from("generate_series"), args.clone()));
    }
    if let Some(e) = &r.unnest_expr {
        return match e.as_ref() {
            Expr::FunctionCall { name, .. } if name == "__unnest_zip" => None,
            e => Some((String::from("unnest"), alloc::vec![e.clone()])),
        };
    }
    if let Some((name, arg)) = &r.jsonb_each_text_arg {
        return Some((name.clone(), alloc::vec![(**arg).clone()]));
    }
    r.table_fn_call.as_deref().cloned()
}

/// A function item, or the wrapper the parser puts around one that reads an
/// earlier item (`LATERAL (SELECT * FROM f(…) AS e) AS e`), as the item.
pub(crate) fn function_item(r: &TableRef) -> Option<(&TableRef, bool)> {
    if let Some(q) = r.lateral_subquery.as_deref() {
        let inner = q.from.as_ref().filter(|f| f.joins.is_empty())?;
        let plain = matches!(q.items.as_slice(), [SelectItem::Wildcard])
            && q.where_.is_none()
            && inner.primary.alias == r.alias;
        return plain
            .then(|| function_item(&inner.primary))
            .flatten()
            .map(|(t, _)| (t, true));
    }
    call(r).map(|_| (r, r.lateral))
}

/// [`item_columns`], with the fields an `unnest` of a row type's array
/// expands to.
pub(crate) fn item_columns_in(cat: &spg_storage::Catalog, item: &TableRef) -> Option<Vec<String>> {
    let rows = crate::select::record_unnest::columns(item, cat);
    match rows.filter(|_| item.unnest_column_aliases.is_empty()) {
        Some(cols) => Some(cols.into_iter().map(|c| c.name).collect()),
        None => item_columns(item),
    }
}

/// The names of a function item's columns: its column alias list, else
/// the function's own columns where it has several, else one named after
/// the item's alias; WITH ORDINALITY adds `ordinality`. `None` for a
/// function whose shape this table does not know.
pub(crate) fn item_columns(item: &TableRef) -> Option<Vec<String>> {
    let (name, _) = call(item)?;
    if !item.unnest_column_aliases.is_empty() {
        return Some(item.unnest_column_aliases.clone());
    }
    let alias = item
        .alias
        .clone()
        .unwrap_or_else(|| String::from(spg_sql::namespace::bare_of(&name)));
    let one_column = item.generate_series_args.is_some() || item.unnest_expr.is_some();
    // a function whose shape is not listed here (the user's) has no names to give
    let mut out = match columns(&name.to_ascii_lowercase()) {
        Some(cols) if cols.len() > 1 => cols.into_iter().map(|c| c.name).collect(),
        Some(_) => alloc::vec![alias],
        None if one_column => alloc::vec![alias],
        None => return None,
    };
    if item.with_ordinality {
        out.push(String::from("ordinality"));
    }
    Some(out)
}
