//! A view's FROM clause, as PostgreSQL's deparse lays it out.

use super::xml_table::xml_table_text;
use super::*;

/// 9.0.0 — the FROM clause as PostgreSQL's deparse lays it out.
///
/// Measured on 18.6. Each comma-separated ITEM is a join tree of its
/// own; a tree with `k` explicit joins opens with `k` parentheses and
/// closes one after each join, and the relations of a tree sit five
/// spaces in while a new item sits four:
///
/// ```text
///    FROM ((d1a a
///      JOIN d1b b ON ((a.id = b.id)))
///      JOIN d1c c ON ((c.id = a.id)))
///
///    FROM d1a a,
///     (d1b b
///      JOIN d1c c ON ((b.id = c.id)))
/// ```
pub(super) fn viewdef_from_text(
    from: &spg_sql::ast::FromClause,
    cat: Option<&spg_storage::Catalog>,
    qualify_in: Option<&spg_storage::Catalog>,
    pretty: bool,
) -> String {
    // The items: the primary, then one per comma.
    let mut items: Vec<(&spg_sql::ast::TableRef, Vec<&spg_sql::ast::FromJoin>)> =
        alloc::vec![(&from.primary, Vec::new())];
    for j in &from.joins {
        if j.comma {
            items.push((&j.table, Vec::new()));
        } else if let Some(last) = items.last_mut() {
            last.1.push(j);
        }
    }
    let rendered: Vec<String> = items
        .iter()
        .map(|(primary, joins)| tree_text(primary, joins, from, (cat, qualify_in), pretty))
        .collect();
    alloc::format!("\n   FROM {}", rendered.join(",\n    "))
}

/// One join tree of `from`: `primary` and the joins on it.
fn tree_text(
    primary: &spg_sql::ast::TableRef,
    joins: &[&spg_sql::ast::FromJoin],
    from: &spg_sql::ast::FromClause,
    (cat, qualify_in): (Option<&spg_storage::Catalog>, Option<&spg_storage::Catalog>),
    pretty: bool,
) -> String {
    let cols = viewdef_columns(from, cat);
    // the pretty form drops the parentheses the grammar puts back
    let (open, close) = if pretty { ("", "") } else { ("(", ")") };
    let mut s = open.repeat(joins.len());
    s.push_str(&item_text(primary, from, (cat, qualify_in), pretty));
    for j in joins {
        s.push_str("\n     ");
        s.push_str(viewdef_join_keyword(j.kind));
        s.push(' ');
        s.push_str(&item_text(&j.table, from, (cat, qualify_in), pretty));
        match viewdef_join_using(j, from, cat) {
            Some(using) => {
                s.push_str(" USING (");
                s.push_str(&using.join(", "));
                s.push(')');
            }
            None => {
                if let Some(on) = &j.on {
                    // PG wraps the ON in a pair of its own, on
                    // top of the one the predicate carries.
                    s.push_str(" ON ");
                    s.push_str(open);
                    s.push_str(&viewdef_predicate_text(
                        on,
                        &cols,
                        (qualify_in, cat),
                        pretty,
                    ));
                    s.push_str(close);
                }
            }
        }
        s.push_str(close);
    }
    s
}

fn item_text(
    r: &spg_sql::ast::TableRef,
    from: &spg_sql::ast::FromClause,
    (cat, qualify_in): (Option<&spg_storage::Catalog>, Option<&spg_storage::Catalog>),
    pretty: bool,
) -> String {
    if let Some(text) = renamed_text(r, cat) {
        return text;
    }
    if let Some(text) = xml_table_text(r, from, cat, qualify_in, pretty)
        .or_else(|| super::json_table::json_table_text(r, from, cat, qualify_in, pretty))
    {
        return text;
    }
    if let Some(text) = cat.and_then(|c| super::fn_items::text(r, c, qualify_in, pretty)) {
        return text;
    }
    // a parenthesised join on the right of an outer join: the tree's own
    // parentheses, or the one pair the pretty form keeps
    if let Some(inner) = r.lateral_subquery.as_deref().and_then(|q| q.from.as_ref())
        && r.nested_join
    {
        let joins: Vec<&spg_sql::ast::FromJoin> = inner.joins.iter().collect();
        let tree = tree_text(&inner.primary, &joins, inner, (cat, qualify_in), pretty);
        return if pretty {
            alloc::format!("({tree})")
        } else {
            tree
        };
    }
    // a derived table, laid out as a query of its own eight columns further in
    if let (Some(q), Some(cat)) = (r.lateral_subquery.as_deref(), cat)
        && let Some(body) = super::sub_select_text(q, cat, qualify_in, pretty, false)
    {
        let lateral = if r.lateral { "LATERAL " } else { "" };
        let mut text = alloc::format!("{lateral}({})", body.replace('\n', "\n        "));
        if let Some(a) = &r.alias {
            text.push(' ');
            text.push_str(&spg_sql::keywords::quote(a));
        }
        if !r.unnest_column_aliases.is_empty() {
            let cols: Vec<String> = (r.unnest_column_aliases.iter())
                .map(|c| spg_sql::keywords::quote(c))
                .collect();
            text.push_str(&alloc::format!("({})", cols.join(", ")));
        }
        return text;
    }
    viewdef_relation_text(r)
}

/// Whether `stmt` is a shape the layout writes: no CTE, each FROM item a
/// relation, an XMLTABLE or a derived table of such a shape.
pub(super) fn lays_out(stmt: &spg_sql::ast::SelectStatement) -> bool {
    let item_ok = |t: &spg_sql::ast::TableRef| {
        if super::fn_items::is_function_item(t) {
            return true;
        }
        let derived = t.lateral_subquery.as_deref().is_none_or(|q| {
            t.wrapped_xml_table().is_some() || (q.unions.is_empty() && lays_out(q))
        });
        derived
            && t.rows_from.is_none()
            && t.unnest_expr.is_none()
            && t.generate_series_args.is_none()
            && t.jsonb_each_text_arg.is_none()
            && t.table_fn_call.is_none()
    };
    stmt.ctes.is_empty()
        && stmt
            .from
            .as_ref()
            .is_none_or(|f| item_ok(&f.primary) && f.joins.iter().all(|j| item_ok(&j.table)))
}

/// `t alias`, the spelling PostgreSQL's deparse uses — no `AS`.
/// A relation with a column list, every column named, as PostgreSQL keeps
/// it: `t x(a, b)`.
fn renamed_text(r: &spg_sql::ast::TableRef, cat: Option<&spg_storage::Catalog>) -> Option<String> {
    let t = &r
        .lateral_subquery
        .as_deref()
        .filter(|_| r.renamed_relation)?
        .from
        .as_ref()?
        .primary;
    let own = cat.and_then(|c| c.get_written(&t.name, t.qualified));
    let mut cols: Vec<String> = own.map_or_else(Vec::new, |t| {
        t.schema().columns.iter().map(|c| c.name.clone()).collect()
    });
    cols.resize(cols.len().max(r.unnest_column_aliases.len()), String::new());
    for (c, a) in cols.iter_mut().zip(&r.unnest_column_aliases) {
        c.clone_from(a);
    }
    let cols: Vec<String> = cols.iter().map(|c| spg_sql::keywords::quote(c)).collect();
    let alias = spg_sql::keywords::quote(&r.name);
    let relation = viewdef_relation_text(t);
    Some(alloc::format!("{relation} {alias}({})", cols.join(", ")))
}

fn viewdef_relation_text(r: &spg_sql::ast::TableRef) -> String {
    // 9.0.0 (C9) — the relation is written the way SQL spells it. The
    // name is a KEY, and its separator is not a character that can
    // travel to a client: `pg_get_viewdef` on a view over `sa.t` came
    // back as `SELECT id\n   FROM sa`, truncated there, and `pg_dump`
    // reported `definition of view "v" appears to be empty`.
    // a system view is held under an internal key; it is written as the
    // statement named it, its implicit alias left out
    let (name, written) = if let Some(b) = r.name.strip_prefix("__spg_info_") {
        let q = spg_sql::keywords::quote(b);
        (alloc::format!("information_schema.{q}"), String::from(b))
    } else if let Some(b) = r.name.strip_prefix("__spg_pg_") {
        let bare = alloc::format!("pg_{b}");
        (spg_sql::keywords::quote(&bare), bare)
    } else {
        (spg_sql::keywords::quote_key(&r.name), r.name.clone())
    };
    match &r.alias {
        Some(a) if *a != written => alloc::format!("{name} {}", spg_sql::keywords::quote(a)),
        _ => name,
    }
}

fn viewdef_join_keyword(kind: spg_sql::ast::JoinKind) -> &'static str {
    use spg_sql::ast::JoinKind as K;
    match kind {
        K::Left => "LEFT JOIN",
        K::Right => "RIGHT JOIN",
        K::FullOuter => "FULL JOIN",
        K::Cross => "CROSS JOIN",
        // A semi join is not reachable from SQL; an inner one is `JOIN`.
        K::Inner | K::Semi => "JOIN",
    }
}

/// The USING column list this join prints, if any. A NATURAL join is
/// deparsed by PostgreSQL as the USING it resolved to, so the common
/// columns are worked out here the same way the executor works them out.
fn viewdef_join_using(
    j: &spg_sql::ast::FromJoin,
    from: &spg_sql::ast::FromClause,
    cat: Option<&spg_storage::Catalog>,
) -> Option<Vec<String>> {
    if let Some(cols) = &j.using_cols {
        return Some(cols.clone());
    }
    if !j.natural {
        return None;
    }
    let cat = cat?;
    let right = cat.get(&j.table.name)?;
    let right_names: Vec<&str> = right
        .schema()
        .columns
        .iter()
        .map(|c| c.name.as_str())
        .collect();
    // Every relation to the LEFT of this one contributes.
    let mut common: Vec<String> = Vec::new();
    let mut left: Vec<&spg_sql::ast::TableRef> = alloc::vec![&from.primary];
    for other in &from.joins {
        if core::ptr::eq(other, j) {
            break;
        }
        left.push(&other.table);
    }
    for l in left {
        let Some(lt) = cat.get(&l.name) else { continue };
        for c in &lt.schema().columns {
            if right_names.contains(&c.name.as_str()) && !common.contains(&c.name) {
                common.push(c.name.clone());
            }
        }
    }
    Some(common)
}

/// Every column the FROM's relations bring, for typing a constant.
pub(super) fn viewdef_columns(
    from: &spg_sql::ast::FromClause,
    cat: Option<&spg_storage::Catalog>,
) -> Vec<spg_storage::ColumnSchema> {
    let Some(cat) = cat else { return Vec::new() };
    let mut out: Vec<spg_storage::ColumnSchema> = Vec::new();
    // by the name as the body was bound (a written `public\0t` is stored as `t`),
    // so the empty search path pg_dump sets still finds it
    for r in core::iter::once(&from.primary).chain(from.joins.iter().map(|j| &j.table)) {
        use spg_sql::namespace::{bare_of, is_qualified, qualified_key, schema_of};
        let key = qualified_key(schema_of(&r.name), bare_of(&r.name));
        if let Some(t) = cat.get_written(&key, r.qualified || is_qualified(&r.name)) {
            out.extend(t.schema().columns.iter().cloned());
        } else if let Some(cols) = builtin_columns(&r.name, cat) {
            out.extend(cols);
        }
    }
    out
}

/// A system catalog's or an `information_schema` view's own columns, the latter each typed as
/// the domain PostgreSQL declares it over.
fn builtin_columns(
    name: &str,
    cat: &spg_storage::Catalog,
) -> Option<Vec<spg_storage::ColumnSchema>> {
    // an information_schema view is bound as `__spg_info_<name>`, a catalog as `__spg_<name>`
    if let Some(view) = name.strip_prefix("__spg_info_") {
        return crate::system_catalog::information_schema_columns(view);
    }
    let catalog = name.strip_prefix("__spg_")?;
    crate::system_catalog::catalog_relation_columns(catalog, cat)
}
