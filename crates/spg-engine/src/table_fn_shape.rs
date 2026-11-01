//! The columns of the built-in table functions whose shape is fixed, for
//! every place that needs it before a row exists: the FROM path, a LATERAL
//! probe, a Describe, and `(f(x)).*`.

use alloc::vec::Vec;

use spg_storage::{ColumnSchema, DataType};

fn col(name: &str, ty: DataType, nullable: bool) -> ColumnSchema {
    ColumnSchema::new(name, ty, nullable)
}

/// `name`'s columns, lowercase `name`; `None` for any other function.
pub(crate) fn columns(name: &str) -> Option<Vec<ColumnSchema>> {
    use DataType::{BigInt, Bool, Char1, Int, Text, TextArray, Timestamptz};
    if let Some(value) = crate::each_table::value_type(name) {
        return Some(crate::each_table::columns(value));
    }
    Some(match name {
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
            col("relid", Text, true),
            col("parentrelid", Text, true),
            col("isleaf", Bool, true),
            col("level", Int, true),
        ],
        "pg_partition_ancestors" => alloc::vec![col("relid", Text, true)],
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

/// Whether `name` (lowercase) returns one record, NULL for a NULL argument.
pub(crate) fn strict_record(name: &str) -> bool {
    matches!(name, "pg_walfile_name_offset" | "pg_split_walfile_name")
}

/// Whether `name` (lowercase) is one of these, each a set in a target list
/// (`pg_get_sequence_data`'s always of one row).
pub(crate) fn returns_set(name: &str) -> bool {
    columns(name).is_some()
}

/// The columns of the record `name(args)` returns: a built-in table
/// function's, the type a populate function's first argument is cast to, a
/// user function's `RETURNS TABLE`, or the composite type it returns (or a
/// set of).
pub(crate) fn record_columns(
    name: &str,
    args: &[spg_sql::ast::Expr],
    cat: &spg_storage::Catalog,
) -> Option<Vec<ColumnSchema>> {
    let lower = name.to_ascii_lowercase();
    if let Some(cols) = columns(&lower) {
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
    let overloads = cat.functions_on_path(name);
    let returns = overloads.first()?.returns.trim();
    if let Some(cols) = crate::select::returns_table_columns(returns) {
        return Some(cols);
    }
    let ty = match returns.get(..6) {
        Some(head) if head.eq_ignore_ascii_case("SETOF ") => returns[6..].trim(),
        _ => returns,
    };
    composite_columns(ty, cat)
}

/// The fields of the composite type or table `ty` names.
fn composite_columns(ty: &str, cat: &spg_storage::Catalog) -> Option<Vec<ColumnSchema>> {
    let key = cat.user_type_key(ty).unwrap_or_else(|| ty.into());
    let def = crate::plpgsql::row_types::composite_def(cat, &key)?;
    Some(def.fields.iter().map(|(f, t)| col(f, *t, true)).collect())
}
