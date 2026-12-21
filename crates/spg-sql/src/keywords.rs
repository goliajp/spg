//! The keywords PostgreSQL 18.6 quotes in an identifier, and its rule for
//! when an identifier needs quotes at all.

/// The keywords whose `pg_get_keywords().catcode` is not `U` (reserved,
/// type-or-function name, column name), sorted for `binary_search`.
const QUOTED: &[&str] = &[
    "all",
    "analyse",
    "analyze",
    "and",
    "any",
    "array",
    "as",
    "asc",
    "asymmetric",
    "authorization",
    "between",
    "bigint",
    "binary",
    "bit",
    "boolean",
    "both",
    "case",
    "cast",
    "char",
    "character",
    "check",
    "coalesce",
    "collate",
    "collation",
    "column",
    "concurrently",
    "constraint",
    "create",
    "cross",
    "current_catalog",
    "current_date",
    "current_role",
    "current_schema",
    "current_time",
    "current_timestamp",
    "current_user",
    "dec",
    "decimal",
    "default",
    "deferrable",
    "desc",
    "distinct",
    "do",
    "else",
    "end",
    "except",
    "exists",
    "extract",
    "false",
    "fetch",
    "float",
    "for",
    "foreign",
    "freeze",
    "from",
    "full",
    "grant",
    "greatest",
    "group",
    "grouping",
    "having",
    "ilike",
    "in",
    "initially",
    "inner",
    "inout",
    "int",
    "integer",
    "intersect",
    "interval",
    "into",
    "is",
    "isnull",
    "join",
    "json",
    "json_array",
    "json_arrayagg",
    "json_exists",
    "json_object",
    "json_objectagg",
    "json_query",
    "json_scalar",
    "json_serialize",
    "json_table",
    "json_value",
    "lateral",
    "leading",
    "least",
    "left",
    "like",
    "limit",
    "localtime",
    "localtimestamp",
    "merge_action",
    "national",
    "natural",
    "nchar",
    "none",
    "normalize",
    "not",
    "notnull",
    "null",
    "nullif",
    "numeric",
    "offset",
    "on",
    "only",
    "or",
    "order",
    "out",
    "outer",
    "overlaps",
    "overlay",
    "placing",
    "position",
    "precision",
    "primary",
    "real",
    "references",
    "returning",
    "right",
    "row",
    "select",
    "session_user",
    "setof",
    "similar",
    "smallint",
    "some",
    "substring",
    "symmetric",
    "system_user",
    "table",
    "tablesample",
    "then",
    "time",
    "timestamp",
    "to",
    "trailing",
    "treat",
    "trim",
    "true",
    "union",
    "unique",
    "user",
    "using",
    "values",
    "varchar",
    "variadic",
    "verbose",
    "when",
    "where",
    "window",
    "with",
    "xmlattributes",
    "xmlconcat",
    "xmlelement",
    "xmlexists",
    "xmlforest",
    "xmlnamespaces",
    "xmlparse",
    "xmlpi",
    "xmlroot",
    "xmlserialize",
    "xmltable",
];

/// True when `s` must be double-quoted to survive as a SQL
/// identifier, mirroring PG's `quote_identifier`: an unquoted
/// identifier must be non-empty, start with `[a-z_]`, contain only
/// `[a-z0-9_]`, and not collide with a non-unreserved keyword.
pub fn needs_quotes(s: &str) -> bool {
    let mut chars = s.chars();
    let Some(first) = chars.next() else {
        return true; // empty → always quote ("")
    };
    if !(first.is_ascii_lowercase() || first == '_') {
        return true;
    }
    if s.chars()
        .any(|c| !(c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_'))
    {
        return true;
    }
    // All-lowercase identifier-safe text: quote iff it is a keyword
    // PG would otherwise reinterpret.
    QUOTED.binary_search(&s).is_ok()
}

/// A relation key written as [`crate::namespace::display_key`] writes it,
/// the schema and the name each quoted as an identifier needs:
/// `"a""b".c`, `"Mixed"`.
#[must_use]
pub fn quote_key(key: &str) -> alloc::string::String {
    use crate::namespace::{PUBLIC, SEP, split_key};
    let (schema, name) = split_key(key);
    if schema.is_empty() || (schema == PUBLIC && !key.contains(SEP)) {
        return quote(name);
    }
    alloc::format!("{}.{}", quote(schema), quote(name))
}

/// `s` as PostgreSQL's `quote_ident` writes it: unchanged when it reads
/// back as itself, else in double quotes with each `"` doubled.
pub fn quote(s: &str) -> alloc::string::String {
    if !needs_quotes(s) {
        return s.into();
    }
    alloc::format!("\"{}\"", s.replace('"', "\"\""))
}

/// The keywords whose `pg_get_keywords().catcode` is `T`, sorted: a name
/// may not be one of them unquoted (`COLLATE binary` is a syntax error).
const TYPE_FUNC_NAME: &[&str] = &[
    "authorization",
    "binary",
    "collation",
    "concurrently",
    "cross",
    "current_schema",
    "freeze",
    "full",
    "ilike",
    "inner",
    "is",
    "isnull",
    "join",
    "left",
    "like",
    "natural",
    "notnull",
    "outer",
    "overlaps",
    "right",
    "similar",
    "tablesample",
    "verbose",
];

/// Whether `s` is a type-or-function-name keyword, in any case.
#[must_use]
pub fn is_type_func_name(s: &str) -> bool {
    TYPE_FUNC_NAME
        .binary_search(&s.to_ascii_lowercase().as_str())
        .is_ok()
}

/// Whether the unquoted `s`, in any case, can be neither a type's nor a function's name:
/// a reserved word, or one the grammar gives a syntax of its own (`coalesce`, `substring`).
#[must_use]
pub(crate) fn names_no_type(s: &str) -> bool {
    let s = s.to_ascii_lowercase();
    QUOTED.binary_search(&s.as_str()).is_ok() && !is_type_func_name(&s) && !is_keyword_type(&s)
}

/// The one-word type names PostgreSQL's grammar reads as a built-in type
/// itself when written without quotes, sorted: `numeric` is
/// `pg_catalog.numeric` whatever the search path holds, where `"numeric"`
/// is looked up on the path like any name. `double` and `national` only
/// begin such a name (`double precision`, `national character`).
const KEYWORD_TYPES: &[&str] = &[
    "bigint",
    "bit",
    "boolean",
    "char",
    "character",
    "dec",
    "decimal",
    "float",
    "int",
    "integer",
    "interval",
    "json",
    "nchar",
    "numeric",
    "real",
    "smallint",
    "time",
    "timestamp",
    "varchar",
];

/// The keyword type names a cast reads without quotes into a target of
/// its own (`::int` is no named target), sorted: a cast target named
/// with one of them was written in quotes.
const OWN_CAST_TARGETS: &[&str] = &[
    "bigint",
    "boolean",
    "float",
    "int",
    "integer",
    "interval",
    "json",
    "timestamp",
];

/// Whether a cast target named `s` (no schema, no typmod) can only have
/// been written in quotes: unquoted, the cast reads that name into a
/// target of its own.
#[must_use]
pub fn is_quoted_only_cast_name(s: &str) -> bool {
    OWN_CAST_TARGETS.binary_search(&s).is_ok()
}

/// Whether the quoted cast target name `s` of [`is_quoted_only_cast_name`]
/// is also a type pg_catalog has (`"interval"`), so the search path
/// reaches it there unless the path lists a schema holding one before
/// pg_catalog; `"int"` and the others are no pg_catalog type's name.
#[must_use]
pub fn is_catalog_cast_name(s: &str) -> bool {
    matches!(s, "interval" | "json" | "timestamp")
}

/// The one-word type names the grammar reads as built-in types.
#[must_use]
pub fn keyword_types() -> &'static [&'static str] {
    KEYWORD_TYPES
}

/// Whether the unquoted type name `s` is one the grammar reads as a
/// built-in type without looking it up on the search path.
#[must_use]
pub fn is_keyword_type(s: &str) -> bool {
    KEYWORD_TYPES.binary_search(&s).is_ok()
}
