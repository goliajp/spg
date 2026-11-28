//! An XMLTABLE item of a view's FROM, as PostgreSQL's deparse writes it:
//! every argument in parentheses, an untyped literal cast to the type it
//! was read as, the column types by their catalog names, and the alias
//! without its column list.

use super::*;
use spg_sql::ast::{CastTarget, Expr, Literal, TableRef};

/// How the item's expressions are written: the columns typing them, the
/// catalog their names are qualified in when the path does not reach them.
pub(super) struct Style<'a> {
    pub(super) cols: &'a [spg_storage::ColumnSchema],
    pub(super) qualify_in: Option<&'a spg_storage::Catalog>,
    pub(super) pretty: bool,
}

pub(super) fn deparse(e: &Expr, st: &Style<'_>) -> String {
    viewdef_predicate_text(e, st.cols, (st.qualify_in, None), st.pretty)
}

/// `e`, a literal of no type taken as `ty`.
pub(super) fn typed(e: &Expr, ty: &CastTarget) -> Expr {
    match e {
        Expr::Literal(Literal::String(_)) => Expr::Cast {
            expr: alloc::boxed::Box::new(e.clone()),
            target: ty.clone(),
        },
        e => e.clone(),
    }
}

/// A type's catalog name, `numeric(5,2)`, `character varying(3)`.
pub(super) fn type_name(ty: &CastTarget, st: &Style<'_>) -> String {
    let probe = typed(&Expr::Literal(Literal::String(String::new())), ty);
    let text = deparse(&probe, st);
    String::from(text.strip_prefix("''::").unwrap_or(&text))
}

/// Each bare column `xt` reads named by the relation to its left that has
/// it, as the deparse names every column of a FROM with several items.
fn qualified(
    xt: &spg_sql::ast::XmlTable,
    r: &TableRef,
    from: &spg_sql::ast::FromClause,
    cat: Option<&spg_storage::Catalog>,
) -> spg_sql::ast::XmlTable {
    let mut out = xt.clone();
    qualify(out.exprs_mut(), r, from, cat);
    out
}

/// Each bare column in `exprs`, read by the FROM item `r`, named by the
/// relation to its left that has it.
pub(super) fn qualify<'e>(
    exprs: impl Iterator<Item = &'e mut Expr>,
    r: &TableRef,
    from: &spg_sql::ast::FromClause,
    cat: Option<&spg_storage::Catalog>,
) {
    use spg_sql::namespace::{bare_of, is_qualified, qualified_key, schema_of};
    let mut left: Vec<(String, Vec<String>)> = Vec::new();
    let items = core::iter::once(&from.primary).chain(from.joins.iter().map(|j| &j.table));
    for t in items.take_while(|t| !core::ptr::eq(*t, r)) {
        let key = qualified_key(schema_of(&t.name), bare_of(&t.name));
        let Some(rel) = cat.and_then(|c| c.get_written(&key, t.qualified || is_qualified(&t.name)))
        else {
            continue;
        };
        let label = t
            .alias
            .clone()
            .unwrap_or_else(|| String::from(bare_of(&t.name)));
        left.push((
            label,
            rel.schema()
                .columns
                .iter()
                .map(|c| c.name.clone())
                .collect(),
        ));
    }
    for e in exprs {
        let _: Result<(), ()> = e.for_each_node_mut(
            &mut |n| {
                if let Expr::Column(c) = n
                    && c.qualifier.is_none()
                    && let Some((label, _)) = left.iter().find(|(_, cs)| cs.contains(&c.name))
                {
                    c.qualifier = Some(label.clone());
                }
                Ok(())
            },
            &mut |_| Ok(()),
        );
    }
}

/// The item `r` written as PostgreSQL's deparse writes it, if it is one.
pub(super) fn xml_table_text(
    r: &TableRef,
    from: &spg_sql::ast::FromClause,
    cat: Option<&spg_storage::Catalog>,
    qualify_in: Option<&spg_storage::Catalog>,
    pretty: bool,
) -> Option<String> {
    let item = r.wrapped_xml_table()?;
    let xt = &qualified(item.xml_table.as_deref()?, r, from, cat);
    let cols = viewdef_columns(from, cat);
    let st = &Style {
        cols: &cols,
        qualify_in,
        pretty,
    };
    let text_ty = CastTarget::Text;
    let arg = |e: &Expr, ty: &CastTarget| alloc::format!("({})", deparse(&typed(e, ty), st));
    let reads_columns = xt.exprs().any(|e| {
        let mut found = false;
        let _: Result<(), ()> = e.clone().for_each_node_mut(
            &mut |n| {
                found |= matches!(n, Expr::Column(_));
                Ok(())
            },
            &mut |_| Ok(()),
        );
        found
    });
    let mut out = String::from(if item.lateral || reads_columns {
        "LATERAL XMLTABLE("
    } else {
        "XMLTABLE("
    });
    if !xt.namespaces.is_empty() {
        let items: Vec<String> = (xt.namespaces.iter())
            .map(|(p, e)| {
                let uri = deparse(&typed(e, &text_ty), st);
                match p {
                    Some(p) => alloc::format!("{uri} AS {}", spg_sql::keywords::quote(p)),
                    None => alloc::format!("DEFAULT {uri}"),
                }
            })
            .collect();
        out.push_str(&alloc::format!("XMLNAMESPACES ({}), ", items.join(", ")));
    }
    let xml_ty = CastTarget::Named(String::from("xml"));
    out.push_str(&alloc::format!(
        "{} PASSING {} COLUMNS ",
        arg(&xt.row, &text_ty),
        arg(&xt.doc, &xml_ty)
    ));
    let columns: Vec<String> = (xt.columns.iter())
        .map(|c| {
            let name = spg_sql::keywords::quote(&c.name);
            let Some(ty) = &c.ty else {
                return alloc::format!("{name} FOR ORDINALITY");
            };
            let mut s = alloc::format!("{name} {}", type_name(ty, st));
            if let Some(d) = &c.default {
                s.push_str(&alloc::format!(" DEFAULT {}", arg(d, ty)));
            }
            if let Some(p) = &c.path {
                s.push_str(&alloc::format!(" PATH {}", arg(p, &text_ty)));
            }
            if c.not_null {
                s.push_str(" NOT NULL");
            }
            s
        })
        .collect();
    out.push_str(&columns.join(", "));
    out.push(')');
    if let Some(a) = &item.alias {
        out.push(' ');
        out.push_str(&spg_sql::keywords::quote(a));
    }
    Some(out)
}
