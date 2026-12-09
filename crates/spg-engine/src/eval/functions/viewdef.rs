//! `pg_get_viewdef`: a view's stored body laid out as PostgreSQL 18.6's
//! deparse lays it out.

use super::*;

mod columns;
mod fn_items;
mod from;
pub(crate) use subquery::sub_select_text;
mod qualify_columns;
mod rows_from;
mod rule_select;
pub(crate) use rule_select::rule_select_text;
mod json_table;
mod set_ops;
mod subquery;
mod tail;
mod unique_aliases;
mod values;
mod xml_table;
use from::{viewdef_columns, viewdef_from_text};
use set_ops::{output_name, set_operation_text};
use tail::{locking_text, row_count_text};

/// A body this renderer does not lay out, in PG's frame: a leading space
/// and a closing `;`, which pg_dump cuts off as the definition's last
/// character.
fn viewdef_fallback(body: &str) -> String {
    alloc::format!(" {};", body.trim().trim_end_matches(';'))
}

/// 8.0.3 — the view body laid out, with every user object the body names
/// qualified when `qualify_in` is given; see `qualify`. Applied to the
/// parsed statement, because the parser drops a relation's schema and a
/// qualified text would come back bare.
pub(crate) fn pg_viewdef_render_in(
    body: &str,
    pretty: bool,
    qualify_in: Option<&spg_storage::Catalog>,
    cat: Option<&spg_storage::Catalog>,
) -> String {
    render(body, pretty, qualify_in, cat, false)
}

/// A query of a SQL-standard routine body laid out as a view's, every
/// column named with its relation, as PostgreSQL 18.6 writes a body even
/// over one relation (`SELECT t.v FROM t`).
pub(crate) fn pg_body_query_render(body: &str, cat: &spg_storage::Catalog) -> String {
    render(body, false, None, Some(cat), true)
}

/// The columns of every subquery of `stmt` named with their relations.
pub(crate) fn qualify_body_subqueries(
    stmt: &mut spg_sql::ast::SelectStatement,
    cat: &spg_storage::Catalog,
) {
    qualify_columns::qualify_subqueries(stmt, cat);
}

fn render(
    body: &str,
    pretty: bool,
    qualify_in: Option<&spg_storage::Catalog>,
    cat: Option<&spg_storage::Catalog>,
    every_column: bool,
) -> String {
    let Ok(spg_sql::ast::Statement::Select(mut stmt)) =
        spg_sql::parser::parse_stored_statement(body)
    else {
        return viewdef_fallback(body);
    };
    // a subquery's relations and columns are named before the path qualifies anything
    unique_aliases::unique_aliases(&mut stmt);
    if let Some(cat) = cat {
        qualify_columns::qualify_subqueries(&mut stmt, cat);
    }
    let qualified_body;
    let body = match (qualify_in, cat) {
        (Some(cat), _) => {
            crate::qualify::qualify_select(&mut stmt, cat, &[]);
            crate::ddl::ts_config_binding::write_configs_for_path(&mut stmt, cat);
            crate::ddl::view_routines::write_routines_for_path(&mut stmt, cat);
            crate::ddl::view_collations::write_collations_for_path(&mut stmt, cat);
            qualified_body = alloc::format!("{}", spg_sql::ast::Statement::Select(stmt.clone()));
            qualified_body.as_str()
        }
        // 9.0.2 (C9) — a body is BOUND at CREATE, so it names every
        // relation exactly; under a path that reaches them it is written
        // bare, the way PostgreSQL writes `FROM t`.
        (None, Some(cat)) => {
            crate::qualify::write_relations_for_path(&mut stmt, cat, false);
            crate::ddl::ts_config_binding::write_configs_for_path(&mut stmt, cat);
            crate::ddl::view_routines::write_routines_for_path(&mut stmt, cat);
            crate::ddl::view_collations::write_collations_for_path(&mut stmt, cat);
            qualified_body = alloc::format!("{}", spg_sql::ast::Statement::Select(stmt.clone()));
            qualified_body.as_str()
        }
        (None, None) => body,
    };
    let text = if stmt.unions.is_empty() {
        // one relation: its columns print bare, as PostgreSQL writes them
        if let Some(cat) = cat {
            qualify_columns::resolve_output_names(&mut stmt, cat);
        }
        if !every_column && stmt.from.as_ref().is_some_and(|f| f.joins.is_empty()) {
            qualify_columns::viewdef_unqualify(&mut stmt);
        } else if let Some(cat) = cat {
            qualify_columns::qualify_columns(&mut stmt, cat);
        }
        select_text(&stmt, cat, qualify_in, pretty, (None, false))
    } else {
        set_operation_text(&stmt, cat, qualify_in, pretty)
    };
    match text {
        Some(t) if stmt.ctes.is_empty() => {
            alloc::format!(
                "{t}{}{}{};",
                order_by_text(&stmt),
                row_count_text(&stmt),
                locking_text(&stmt)
            )
        }
        _ => viewdef_fallback(body),
    }
}

/// One SELECT's clauses through HAVING as PostgreSQL lays them out, its
/// output columns named `names` when given; `None` for a shape that is not
/// laid out.
fn select_text(
    stmt: &spg_sql::ast::SelectStatement,
    cat: Option<&spg_storage::Catalog>,
    qualify_in: Option<&spg_storage::Catalog>,
    pretty: bool,
    (names, in_subquery): (Option<&[String]>, bool),
) -> Option<String> {
    // v7.39 (round 336, V58) — GROUP BY / HAVING are laid out, each on its
    // own line at PG's own indent (measured on 18.4: two spaces for GROUP
    // BY / WHERE, one for HAVING). CTEs, joins of functions and LIMIT
    // still fall back to the stored body.
    if !stmt.ctes.is_empty() {
        return None;
    }
    // a body with no FROM is laid out the same way, without it
    let from = stmt.from.as_ref();
    let laid_out = from::lays_out(stmt, cat);
    if !laid_out {
        return None;
    }
    let mut out = String::from(" SELECT ");
    if !stmt.distinct_on.is_empty() {
        let keys: Vec<String> = stmt
            .distinct_on
            .iter()
            .map(|e| alloc::format!("{e}"))
            .collect();
        out.push_str(&alloc::format!("DISTINCT ON ({}) ", keys.join(", ")));
    } else if stmt.distinct {
        out.push_str("DISTINCT ");
    }
    // The columns every relation in the FROM brings, which is what types a
    // constant in the predicate. A name two relations share resolves to
    // the first, which is enough: what is read off it is the TYPE.
    let cols = from.map(|f| viewdef_columns(f, cat)).unwrap_or_default();
    let items: Vec<String> = stmt
        .items
        .iter()
        .enumerate()
        .map(|(n, i)| {
            let text = viewdef_item_text(i, &cols, (qualify_in, cat), pretty);
            // an item without an alias is named as PG names it; a bare column
            // already is, by its own name
            let implicit = match i {
                // a subquery's `?column?` goes unwritten
                spg_sql::ast::SelectItem::Expr { expr, alias: None } => {
                    Some(crate::select::default_output_name(expr, false))
                        .filter(|n| !(in_subquery && n == "?column?"))
                }
                _ => None,
            };
            // a later arm of a set operation names a column only where its
            // own name, implicit or not, differs from the first arm's
            let own = output_name(i).or(implicit.clone().filter(|_| names.is_some()));
            match names.and_then(|ns| ns.get(n)).cloned().or(implicit) {
                Some(name) if own.as_deref() != Some(name.as_str()) => {
                    let bare = match i {
                        spg_sql::ast::SelectItem::Expr { expr, .. } => {
                            viewdef_predicate_text(expr, &cols, (qualify_in, cat), pretty)
                        }
                        _ => text,
                    };
                    alloc::format!("{bare} AS {}", spg_sql::keywords::quote(&name))
                }
                _ => text,
            }
        })
        .collect();
    out.push_str(&items.join(",\n    "));
    let (sample, filter) = stmt.written_filters();
    if let Some(from) = from {
        out.push_str(&viewdef_from_text(from, cat, qualify_in, pretty));
        if let Some(sample) = sample {
            out.push_str(&alloc::format!(" {sample}"));
        }
    }
    if let Some(w) = filter {
        out.push_str("\n  WHERE ");
        out.push_str(&viewdef_predicate_text(w, &cols, (qualify_in, cat), pretty));
    }
    // Measured on PG 18.4: `  GROUP BY v`, ` HAVING (count(*) > 1)` —
    // HAVING sits one space in, GROUP BY two.
    if let Some(g) = &stmt.group_by {
        let keys: Vec<String> = g.iter().map(|e| alloc::format!("{e}")).collect();
        out.push_str("\n  GROUP BY ");
        let keys = keys.join(", ");
        out.push_str(if keys.is_empty() { "()" } else { &keys });
    }
    if let Some(h) = &stmt.having {
        out.push_str("\n HAVING ");
        out.push_str(&viewdef_predicate_text(h, &cols, (qualify_in, cat), pretty));
    }
    Some(out)
}

/// `  ORDER BY …` on a line of its own, two spaces in, or nothing.
fn order_by_text(stmt: &spg_sql::ast::SelectStatement) -> String {
    if stmt.order_by.is_empty() {
        return String::new();
    }
    let keys: Vec<String> = stmt
        .order_by
        .iter()
        .map(|o| {
            let mut t = viewdef_expr_text(&match &o.collation {
                Some(c) => spg_sql::ast::Expr::Collate {
                    expr: alloc::boxed::Box::new(o.expr.clone()),
                    // PostgreSQL 18.6 prints a built-in unqualified
                    collation: c
                        .strip_prefix(crate::collate::names::IN_CATALOG)
                        .unwrap_or(c)
                        .into(),
                    token: spg_sql::ast::SrcToken::NONE,
                },
                None => o.expr.clone(),
            });
            if o.desc {
                t.push_str(" DESC");
            }
            // only the order that is not the direction's default
            match o.nulls_first {
                Some(true) if !o.desc => t.push_str(" NULLS FIRST"),
                Some(false) if o.desc => t.push_str(" NULLS LAST"),
                _ => {}
            }
            t
        })
        .collect();
    alloc::format!("\n  ORDER BY {}", keys.join(", "))
}

/// A view's predicate in the catalog form — the same renderer a CHECK
/// constraint and an index predicate use. It was `Display`, so a view
/// read back `(name LIKE 'x%')` where PostgreSQL reads
/// `(name ~~ 'x%'::text)`.
fn viewdef_predicate_text(
    e: &spg_sql::ast::Expr,
    cols: &[spg_storage::ColumnSchema],
    (qualify_in, view): (Option<&spg_storage::Catalog>, Option<&spg_storage::Catalog>),
    pretty: bool,
) -> String {
    let src = alloc::format!("{e}");
    crate::catalog_deparse::predicate_text_view(&src, cols, qualify_in, pretty, view)
        .map_or_else(|| viewdef_expr_text(e), |s| viewdef_detokenize(&s))
}

/// v7.39 (round 336, V58) — one projection item as the view definition
/// prints it. SPG's own `count_star()` spelling is PG's `count(*)`, and a
/// reflected definition must not carry the engine's internal vocabulary
/// (the same rule round 323 applied to error messages).
fn viewdef_item_text(
    item: &spg_sql::ast::SelectItem,
    cols: &[spg_storage::ColumnSchema],
    (qualify_in, view): (Option<&spg_storage::Catalog>, Option<&spg_storage::Catalog>),
    pretty: bool,
) -> String {
    let whole = alloc::format!("{item}");
    // the expression as the predicate deparse writes it (`'x'::text`), and
    // its alias as the item writes it
    if let spg_sql::ast::SelectItem::Expr { expr, .. } = item
        && let Some(alias) = whole.strip_prefix(&alloc::format!("{expr}"))
    {
        return viewdef_predicate_text(expr, cols, (qualify_in, view), pretty) + alias;
    }
    viewdef_detokenize(&whole)
}

fn viewdef_expr_text(e: &spg_sql::ast::Expr) -> String {
    viewdef_detokenize(&alloc::format!("{e}"))
}

fn viewdef_detokenize(s: &str) -> String {
    s.replace("count_star()", "count(*)")
}
