//! The columns of MySQL's `information_schema` that compare without
//! regard to case: MySQL 9.7 gives them `utf8mb3_tolower_ci` (names of
//! constraints, columns and indexes) or `utf8mb3_general_ci` (words such
//! as IS_NULLABLE), so `WHERE column_name = 'ID'` finds `id` and ORDER BY
//! sorts `fk1` before `PRIMARY`. Its other text columns (table and schema
//! names among them) are `utf8mb3_bin`.

/// Each view SPG answers, and its case-insensitive columns (read from
/// MySQL 9.7's own `information_schema.columns`).
const FOLDED: &[(&str, &[&str])] = &[
    ("check_constraints", &["constraint_name"]),
    (
        "column_privileges",
        &[
            "grantee",
            "table_catalog",
            "table_schema",
            "table_name",
            "column_name",
            "privilege_type",
            "is_grantable",
        ],
    ),
    (
        "columns",
        &[
            "column_name",
            "is_nullable",
            "character_set_name",
            "collation_name",
            "extra",
            "privileges",
        ],
    ),
    (
        "key_column_usage",
        &["constraint_name", "column_name", "referenced_column_name"],
    ),
    (
        "referential_constraints",
        &["constraint_name", "unique_constraint_name"],
    ),
    (
        "role_column_grants",
        &[
            "grantor",
            "grantor_host",
            "grantee_host",
            "table_catalog",
            "privilege_type",
            "is_grantable",
        ],
    ),
    (
        "role_table_grants",
        &[
            "grantor",
            "grantor_host",
            "grantee_host",
            "table_catalog",
            "privilege_type",
            "is_grantable",
        ],
    ),
    (
        "routines",
        &[
            "specific_name",
            "routine_name",
            "character_set_name",
            "collation_name",
            "routine_body",
            "parameter_style",
            "is_deterministic",
            "character_set_client",
            "collation_connection",
            "database_collation",
        ],
    ),
    (
        "schemata",
        &["default_character_set_name", "default_collation_name"],
    ),
    (
        "statistics",
        &[
            "index_name",
            "column_name",
            "collation",
            "nullable",
            "comment",
            "is_visible",
        ],
    ),
    ("table_constraints", &["constraint_name"]),
    (
        "table_privileges",
        &[
            "grantee",
            "table_catalog",
            "table_schema",
            "table_name",
            "privilege_type",
            "is_grantable",
        ],
    ),
    (
        "tables",
        &[
            "engine",
            "table_collation",
            "create_options",
            "table_comment",
        ],
    ),
    (
        "triggers",
        &[
            "trigger_name",
            "action_orientation",
            "action_reference_old_row",
            "action_reference_new_row",
            "character_set_client",
            "collation_connection",
            "database_collation",
        ],
    ),
    ("views", &["character_set_client", "collation_connection"]),
];

/// Whether column `column` of the view materialised as `view`
/// (`__spg_info_<name>`) compares without regard to case.
pub(crate) fn folds(view: &str, column: &str) -> bool {
    let name = view.strip_prefix("__spg_info_").unwrap_or(view);
    FOLDED
        .iter()
        .any(|(v, cols)| *v == name && cols.iter().any(|c| c.eq_ignore_ascii_case(column)))
}
