//! The FROM clause of a view over a list of scalar table functions.

use alloc::{format, string::String, vec::Vec};

use spg_sql::ast::{CallSyntax, Expr, TableRef};
use spg_sql::keywords::quote;
use spg_storage::Catalog;

pub(super) fn can_render(item: &TableRef, catalog: &Catalog) -> bool {
    let Some(entries) = item.rows_from.as_ref() else {
        return false;
    };
    if entries.is_empty()
        || (entries.len() == 1 && item.alias.is_some() && item.unnest_column_aliases.is_empty())
    {
        return false;
    }
    if !entries.iter().all(|(name, args)| {
        let (name, _) = TableRef::rows_from_call(name, args);
        matches!(
            name,
            "generate_series"
                | "unnest"
                | "string_to_table"
                | "regexp_split_to_table"
                | "jsonb_array_elements"
                | "json_array_elements"
                | "jsonb_array_elements_text"
                | "json_array_elements_text"
                | "jsonb_object_keys"
                | "json_object_keys"
                | "generate_subscripts"
        )
    }) {
        return false;
    }
    crate::select::rows_from::columns(item, catalog).is_some_and(|cols| {
        cols.iter().enumerate().all(|(i, col)| {
            cols[..i]
                .iter()
                .all(|prior| !prior.name.eq_ignore_ascii_case(&col.name))
        })
    })
}

pub(super) fn text(
    item: &TableRef,
    catalog: &Catalog,
    qualify_in: Option<&Catalog>,
    pretty: bool,
) -> Option<String> {
    if !can_render(item, catalog) {
        return None;
    }
    let entries = item.rows_from.as_ref()?;
    let (name, _) = TableRef::rows_from_call(&entries.first()?.0, &entries.first()?.1);
    let calls: Vec<String> = entries
        .iter()
        .map(|(name, args)| {
            let (name, args) = TableRef::rows_from_call(name, args);
            let call = Expr::FunctionCall {
                syntax: CallSyntax::Written,
                name: name.into(),
                args: args.to_vec(),
            };
            super::viewdef_predicate_text(&call, &[], (qualify_in, Some(catalog)), pretty)
        })
        .collect();
    let calls = if let [single] = calls.as_slice() {
        single.clone()
    } else {
        format!("ROWS FROM({})", calls.join(", "))
    };
    let cols: Vec<_> = crate::select::rows_from::columns(item, catalog)?
        .iter()
        .map(|column| quote(&column.name))
        .collect();
    let alias = quote(item.alias.as_deref().unwrap_or(name));
    let ordinality = if item.with_ordinality {
        " WITH ORDINALITY"
    } else {
        ""
    };
    Some(format!("{calls}{ordinality} {alias}({})", cols.join(", ")))
}
