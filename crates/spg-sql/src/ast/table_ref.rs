use alloc::{boxed::Box, format, string::String, vec::Vec};

use core::fmt;

use super::{
    CastTarget, Expr, JsonTable, SampleMethod, SelectItem, SelectStatement, SrcToken, XmlTable,
};

#[derive(Debug, Clone, PartialEq, Default)]
pub struct TableRef {
    /// 9.0.0 — where this relation is named; see [`SrcToken`].
    pub token: SrcToken,
    pub name: String,
    /// The client wrote a schema in front of this name: a relation in
    /// `public` is keyed by its bare name, yet `public.t` and `t` resolve
    /// apart once another schema on the `search_path` has a `t`.
    pub qualified: bool,
    pub alias: Option<String>,
    /// `alias` is the name a catalog relation was written by, which the
    /// parser keeps there after giving the relation its internal name; the
    /// statement wrote no alias.
    pub alias_is_written_name: bool,
    /// The sample syntax behind this relation's execution predicate.
    pub sample_method: Option<SampleMethod>,
    /// `FROM ONLY t`: do not descend into `t`'s children
    pub only: bool,
    /// `AS OF SEGMENT '<id>'`: read only the rows of that cold-tier segment
    pub as_of_segment: Option<u32>,
    /// `FROM unnest(<expr>) [AS] <alias>` set-returning source. When `Some`, `name` is the alias
    /// (defaulting to `"unnest"` when no `AS` is given) and the engine builds a synthetic
    /// single-column table by evaluating the expression once at SELECT entry. Each TEXT[] element
    /// becomes one row; NULL elements become NULL cells. v7.11 supported uncorrelated UNNEST only
    /// as the FROM primary; v7.13.2 (mailrs round-6 S5) widens to UNNEST in any FROM-list position
    /// (cross-join with regular tables).
    pub unnest_expr: Option<Box<Expr>>,
    /// `f(…) AS alias(col, …)`: the names the item's columns take; empty for none
    pub unnest_column_aliases: Vec<String>,
    /// 9.2.0 — `f(…) AS [alias](col type, …)`: the column definition list a
    /// function returning `record` takes
    pub column_defs: Vec<(String, CastTarget)>,
    /// `WITH ORDINALITY` on an unnest-channel SRF — when true, the row-stream gains a trailing
    /// BIGINT column counting rows from 1 in element order. PG names it `ordinality`; a second
    /// entry in the column-alias list renames it.
    pub with_ordinality: bool,
    /// `FROM generate_series(start, stop [, step])`: integers by an integer
    /// step, timestamps by an interval; exclusive with `unnest_expr`.
    pub generate_series_args: Option<Vec<Expr>>,
    /// `LATERAL (SELECT …)`: run per row of the preceding FROM items with
    /// their columns substituted; exclusive with `name` and the other sources.
    pub lateral_subquery: Option<Box<SelectStatement>>,
    /// The parser lowered a written `FROM (VALUES …)` into the derived query.
    pub written_values: bool,
    /// The item may read the FROM items before it: written `LATERAL`, or a function call.
    pub lateral: bool,
    /// The parser's wrapper around a function reading an earlier item, `LATERAL f(…) AS e`.
    pub srf_wrapper: bool,
    /// `jsonb_each_text(<expr>)` as a FROM item: one (key, value) text row per member, per outer
    /// row under LATERAL. The first slot is the lowercase function (`jsonb_each`,
    /// `jsonb_each_text`, `json_each`, `json_each_text`), so the executor renders the value
    /// column as JSON text or unwrapped text.
    pub jsonb_each_text_arg: Option<(String, Box<Expr>)>,
    /// v7.39 (read01 partitionfuncs.c) — generic FROM-position table
    /// function channel: `(lowercase fn name, args)`. Carries
    /// `pg_partition_tree` / `pg_partition_ancestors`; the executor dispatches by name.
    pub table_fn_call: Option<Box<(String, Vec<Expr>)>>,
    /// The function a FROM item was written as calling, lower case, whatever it was rewritten to.
    pub written_function: Option<String>,
    /// v7.39 (read01 round 78) — this FROM item is a call to a function that returns a BASE type,
    /// so the item's row type IS that scalar: a whole-row reference to it yields the value, not a
    /// one-field composite (`SELECT j FROM jsonb_array_elements('[1]') AS j` → `1`, PG). The
    /// desugared shape is indistinguishable from a hand-written `FROM (SELECT unnest(…)) s`, which
    /// is a subquery and does NOT collapse — only the parser knows which one it built, so it says
    /// so here.
    pub scalar_fn_item: bool,
    /// The parser moved this set-returning call here from a select list with no FROM (`SELECT
    /// generate_series(1, 2)`): no one wrote it in FROM, which PostgreSQL tells apart (a locking
    /// clause over it is refused as over a target-list SRF).
    pub from_target_list: bool,
    /// `ROWS FROM (f(a), g(b))`: table functions zipped row by row, the shorter padded with NULLs
    pub rows_from: Option<Vec<(String, Vec<Expr>)>>,
    /// `JSON_TABLE(doc, '$path' COLUMNS (...))`, whose doc may read the items to its left
    pub json_table: Option<Box<JsonTable>>,
    /// `XMLTABLE(…)`, which reads the items to its left like JSON_TABLE
    pub xml_table: Option<Box<XmlTable>>,
    /// A parenthesised join on the right of an outer join, `x LEFT JOIN (a
    /// JOIN b ON …) ON …`, carried as the derived table `lateral_subquery`
    /// until the engine names its columns after `a` and `b`.
    pub nested_join: bool,
    /// A relation written with a column list, `t AS x(a, b)`, carried as
    /// the derived table `(SELECT * FROM t) x(a, b)` and written back as it was written.
    pub renamed_relation: bool,
}

impl TableRef {
    /// Whether a relation the parser named `name` keeps the name it was
    /// written by as its alias: a catalog name written with no alias and
    /// renamed (`written`), or the internal name written with the catalog
    /// name as its alias (`__spg_info_columns AS columns`, `__spg_pg_class AS
    /// pg_class`), which is how earlier builds printed a renamed catalog
    /// relation into stored text.
    #[must_use]
    pub fn alias_is_written_name(name: &str, alias: Option<&str>, written: Option<&str>) -> bool {
        match (alias, written) {
            (None, Some(w)) => w != name,
            (Some(a), None) => catalog_written(name).is_some_and(|(_, w)| w == a),
            _ => false,
        }
    }

    /// The written call behind one entry of the ROWS FROM execution list.
    #[must_use]
    pub fn rows_from_call<'a>(name: &'a str, args: &'a [Expr]) -> (&'a str, &'a [Expr]) {
        match (name, args) {
            (
                "__array",
                [
                    Expr::FunctionCall {
                        name, args: inner, ..
                    },
                ],
            ) => match name.as_str() {
                "string_to_array" => ("string_to_table", inner),
                "__regexp_split_to_table" => ("regexp_split_to_table", inner),
                "jsonb_array_elements"
                | "json_array_elements"
                | "jsonb_array_elements_text"
                | "json_array_elements_text"
                | "jsonb_object_keys"
                | "json_object_keys"
                | "skeys"
                | "svals"
                | "generate_subscripts" => (name, inner),
                _ => ("unnest", args),
            },
            ("__array" | "__rows_from_unnest", _) => ("unnest", args),
            (name, args) => (name, args),
        }
    }

    /// Arguments of an aliased string_to_table lowered to an array source.
    #[must_use]
    pub fn written_string_to_table_args(&self) -> Option<&[Expr]> {
        if self.written_function.as_deref() != Some("string_to_table") {
            return None;
        }
        self.alias.as_ref()?;
        match self.unnest_expr.as_deref()? {
            Expr::FunctionCall { name, args, .. }
                if name == "string_to_array" && matches!(args.len(), 2 | 3) =>
            {
                Some(args)
            }
            _ => None,
        }
    }

    /// Rows of a written VALUES source, held in its lowered query.
    pub fn values_rows(&self) -> Option<impl Iterator<Item = &[SelectItem]>> {
        let query = self
            .lateral_subquery
            .as_deref()
            .filter(|_| self.written_values)?;
        Some(
            core::iter::once(query.items.as_slice())
                .chain(query.unions.iter().map(|(_, row)| row.items.as_slice())),
        )
    }
}

pub(super) fn write_values<'a>(
    f: &mut fmt::Formatter<'_>,
    rows: impl Iterator<Item = &'a [SelectItem]>,
) -> fmt::Result {
    f.write_str("VALUES ")?;
    for (i, row) in rows.enumerate() {
        if i > 0 {
            f.write_str(", ")?;
        }
        f.write_str("(")?;
        for (j, item) in row.iter().enumerate() {
            if j > 0 {
                f.write_str(", ")?;
            }
            let SelectItem::Expr { expr, .. } = item else {
                return Err(fmt::Error);
            };
            write!(f, "{expr}")?;
        }
        f.write_str(")")?;
    }
    Ok(())
}

/// The schema and name a catalog relation the parser renamed was written
/// by: `__spg_info_columns` is `information_schema.columns`,
/// `__spg_pg_class` is `pg_catalog.pg_class`.
pub(super) fn catalog_written(name: &str) -> Option<(&'static str, String)> {
    if let Some(rest) = name.strip_prefix("__spg_pg_") {
        return Some(("pg_catalog", format!("pg_{rest}")));
    }
    [
        ("__spg_info_", "information_schema"),
        ("__spg_mysql_", "mysql"),
    ]
    .into_iter()
    .find_map(|(prefix, schema)| Some((schema, String::from(name.strip_prefix(prefix)?))))
}
