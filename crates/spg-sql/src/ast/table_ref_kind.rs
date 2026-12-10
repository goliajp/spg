//! What kind of FROM item a `TableRef` is.

use super::{FromItemKind, TableRef};

impl TableRef {
    /// Whether this FROM item NAMES A RELATION — a table, view or CTE —
    /// rather than producing its own rows.
    ///
    /// A total destructure (no `..`), so a field added to `TableRef` is a
    /// compile error here rather than a gap in one of the callers' own
    /// lists; `scalar_fn_item` produces its own row too.
    #[must_use]
    pub fn names_a_relation(&self) -> bool {
        self.kind() == FromItemKind::Relation
    }

    /// What this FROM item is. A total destructure, so a field added to
    /// `TableRef` fails to compile here; the parser fills at most one slot.
    #[must_use]
    pub fn kind(&self) -> FromItemKind {
        let Self {
            token: _,
            name: _,
            qualified: _,
            alias: _,
            alias_is_written_name: _,
            sample_method: _,
            only: _,
            as_of_segment: _,
            unnest_column_aliases: _,
            column_defs: _,
            with_ordinality: _,
            scalar_fn_item,
            from_target_list: _,
            unnest_expr,
            generate_series_args,
            lateral_subquery,
            written_values: _,
            lateral: _,
            srf_wrapper: _,
            nested_join: _,
            renamed_relation: _,
            jsonb_each_text_arg,
            table_fn_call,
            written_function: _,
            rows_from,
            json_table,
            xml_table,
        } = self;
        if unnest_expr.is_some() {
            FromItemKind::Unnest
        } else if generate_series_args.is_some() {
            FromItemKind::GenerateSeries
        } else if lateral_subquery.is_some() {
            FromItemKind::Subquery
        } else if jsonb_each_text_arg.is_some() {
            FromItemKind::JsonbEach
        } else if table_fn_call.is_some() {
            FromItemKind::TableFn
        } else if rows_from.is_some() {
            FromItemKind::RowsFrom
        } else if json_table.is_some() {
            FromItemKind::JsonTable
        } else if xml_table.is_some() {
            FromItemKind::XmlTable
        } else if *scalar_fn_item {
            FromItemKind::ScalarFn
        } else {
            FromItemKind::Relation
        }
    }
}
