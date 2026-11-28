//! A JSON_TABLE item of a view's FROM, as PostgreSQL's deparse writes it:
//! laid out over lines, the document typed, each path in its canonical
//! jsonpath spelling and named `json_table_path_N` in the order they are
//! written, the column types by their catalog names, a column read as
//! JSON_QUERY reads it with its wrapper and quotes, and LATERAL where the
//! document reads a column. The alias keeps its column list, which
//! PostgreSQL's own deparse drops.

use super::xml_table::{Style, deparse, qualify, type_name, typed};
use super::*;
use spg_sql::ast::{CastTarget, Expr, JsonTableColumn, JsonTableOnBehavior, TableRef};

fn jsonpath(p: &str) -> String {
    let canonical = crate::json::jsonpath::canonical(p).unwrap_or_else(|_| String::from(p));
    alloc::format!("'{}'", canonical.replace('\'', "''"))
}

fn is_json(name: &str) -> bool {
    matches!(name, "json" | "jsonb")
}

/// The item `r` written as PostgreSQL's deparse writes it, if it is one.
pub(super) fn json_table_text(
    r: &TableRef,
    from: &spg_sql::ast::FromClause,
    cat: Option<&spg_storage::Catalog>,
    qualify_in: Option<&spg_storage::Catalog>,
    pretty: bool,
) -> Option<String> {
    let item = match r.lateral_subquery.as_deref().and_then(|q| q.from.as_ref()) {
        Some(inner) if r.srf_wrapper => &inner.primary,
        _ => r,
    };
    let mut jt = item.json_table.as_deref()?.clone();
    let exprs = core::iter::once(&mut *jt.doc).chain(jt.passing.iter_mut().map(|(_, e)| e));
    qualify(exprs, r, from, cat);
    let cols = viewdef_columns(from, cat);
    let st = &Style {
        cols: &cols,
        qualify_in,
        pretty,
    };
    let mut reads = false;
    for e in core::iter::once(&*jt.doc).chain(jt.passing.iter().map(|(_, e)| e)) {
        crate::describe::walk_expr(e, &mut |n| reads |= matches!(n, Expr::Column(_)));
    }
    let mut out = String::from(if reads {
        "LATERAL JSON_TABLE("
    } else {
        "JSON_TABLE("
    });
    let doc = deparse(&typed(&jt.doc, &CastTarget::Jsonb), st);
    out.push_str(&alloc::format!(
        "\n            {doc}, {} AS json_table_path_0",
        jsonpath(&jt.row_path)
    ));
    if !jt.passing.is_empty() {
        let vars: Vec<String> = (jt.passing.iter())
            .map(|(n, e)| alloc::format!("{} AS {}", deparse(e, st), spg_sql::keywords::quote(n)))
            .collect();
        out.push_str("\n            PASSING\n                ");
        out.push_str(&vars.join(",\n                "));
    }
    let mut paths = 0;
    columns(&mut out, &jt.columns, 12, &mut paths, st);
    if jt.on_error == JsonTableOnBehavior::Error {
        out.push_str(" ERROR ON ERROR");
    }
    out.push_str("\n        )");
    if let Some(a) = &item.alias {
        out.push(' ');
        out.push_str(&spg_sql::keywords::quote(a));
    }
    if !r.unnest_column_aliases.is_empty() {
        let names: Vec<String> = (r.unnest_column_aliases.iter())
            .map(|c| spg_sql::keywords::quote(c))
            .collect();
        out.push_str(&alloc::format!("({})", names.join(", ")));
    }
    Some(out)
}

/// A COLUMNS block `at` spaces in, its NESTED paths numbered on from `paths`.
fn columns(
    out: &mut String,
    cols: &[JsonTableColumn],
    at: usize,
    paths: &mut usize,
    st: &Style<'_>,
) {
    let pad = " ".repeat(at);
    let inner = " ".repeat(at + 4);
    out.push_str(&alloc::format!("\n{pad}COLUMNS ("));
    for (i, c) in cols.iter().enumerate() {
        out.push_str(if i == 0 { "\n" } else { ",\n" });
        out.push_str(&inner);
        match c {
            JsonTableColumn::Ordinality { name } => {
                out.push_str(&alloc::format!(
                    "{} FOR ORDINALITY",
                    spg_sql::keywords::quote(name)
                ));
            }
            JsonTableColumn::Nested {
                path,
                columns: nested,
            } => {
                *paths += 1;
                out.push_str(&alloc::format!(
                    "NESTED PATH {} AS json_table_path_{paths}",
                    jsonpath(path)
                ));
                columns(out, nested, at + 4, paths, st);
            }
            JsonTableColumn::Regular {
                name,
                path,
                exists,
                on_empty,
                on_error,
                ..
            } => {
                let spec = crate::sqljson::ColumnSpec::of(c).expect("a regular column");
                let shown = type_name(&spec.target, st);
                let mut s = alloc::format!("{} {shown}", spg_sql::keywords::quote(name));
                let query = !*exists && spec.formatted;
                if query && !is_json(&shown) && !shown.ends_with(']') {
                    s.push_str(" FORMAT JSON");
                }
                s.push_str(if *exists { " EXISTS PATH " } else { " PATH " });
                s.push_str(&jsonpath(path));
                if query {
                    s.push_str(match spec.wrapper {
                        "conditional" => " WITH CONDITIONAL WRAPPER",
                        "unconditional" => " WITH UNCONDITIONAL WRAPPER",
                        _ => " WITHOUT WRAPPER",
                    });
                    s.push_str(if spec.omit_quotes {
                        " OMIT QUOTES"
                    } else {
                        " KEEP QUOTES"
                    });
                }
                for (b, on) in [(on_empty, "EMPTY"), (on_error, "ERROR")] {
                    match b {
                        JsonTableOnBehavior::Null => {}
                        JsonTableOnBehavior::False if *exists => {}
                        JsonTableOnBehavior::Default(d) => {
                            let d = deparse(&typed(d, &spec.target), st);
                            s.push_str(&alloc::format!(" DEFAULT {d} ON {on}"));
                        }
                        other => {
                            let kw = other.keyword().unwrap_or("");
                            s.push_str(&alloc::format!(" {kw} ON {on}"));
                        }
                    }
                }
                out.push_str(&s);
            }
        }
    }
    out.push_str(&alloc::format!("\n{pad})"));
}
