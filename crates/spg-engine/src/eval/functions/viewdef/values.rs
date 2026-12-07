use alloc::{format, string::String, vec::Vec};
use spg_sql::ast::{CastTarget, Expr, Literal, SelectItem, TableRef};
use spg_sql::keywords::quote;
use spg_storage::{Catalog, DataType};

pub(super) fn text(
    table: &TableRef,
    (cat, qualify_in): (Option<&Catalog>, Option<&Catalog>),
    pretty: bool,
) -> Option<String> {
    let rows = table.values_rows()?;
    let columns = cat.and_then(|cat| {
        crate::describe::relation_columns(table, cat, crate::describe::Typing::Static, &[], 0)
    });
    let rows = rows
        .map(|row| {
            let items = row
                .iter()
                .enumerate()
                .map(|(i, item)| {
                    let SelectItem::Expr { expr, .. } = item else {
                        return None;
                    };
                    let ty = columns.as_ref().and_then(|cols| cols.get(i)).map(|c| c.ty);
                    Some(item_text(expr, ty, (qualify_in, cat), pretty))
                })
                .collect::<Option<Vec<_>>>()?;
            Some(format!("({})", items.join(",")))
        })
        .collect::<Option<Vec<_>>>()?;
    let alias = table.alias.as_deref().unwrap_or("unnamed_subquery");
    let lateral = if table.lateral { "LATERAL " } else { "" };
    let mut out = format!("{lateral}( VALUES {}) {}", rows.join(", "), quote(alias));
    if !table.unnest_column_aliases.is_empty() {
        let width = table.lateral_subquery.as_deref()?.items.len();
        let names: Vec<_> = (0..width)
            .map(|i| match table.unnest_column_aliases.get(i) {
                Some(name) => quote(name),
                None => format!("column{}", i + 1),
            })
            .collect();
        out.push_str(&format!("({})", names.join(", ")));
    }
    Some(out)
}

fn item_text(
    expr: &Expr,
    ty: Option<DataType>,
    catalog: (Option<&Catalog>, Option<&Catalog>),
    pretty: bool,
) -> String {
    if matches!(expr, Expr::Literal(Literal::String(_) | Literal::Null)) {
        // an unknown in a VALUES tuple takes its type from the whole column
        if ty != Some(DataType::Text) {
            return super::viewdef_expr_text(expr);
        }
        let cast = Expr::Cast {
            expr: alloc::boxed::Box::new(expr.clone()),
            target: CastTarget::Text,
        };
        return super::viewdef_predicate_text(&cast, &[], catalog, pretty);
    }
    super::viewdef_predicate_text(expr, &[], catalog, pretty)
}
