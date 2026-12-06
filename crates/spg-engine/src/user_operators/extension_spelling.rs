//! `OPERATOR(s.op)` for an operator an extension installed in `s` brings,
//! which pg_dump writes where the search path does not reach `s`
//! (`e OPERATOR(public.<->) '[1,2]'::public.vector`): it is the built-in
//! operator of that symbol when an operand is of a type of that extension,
//! a user operator being unable to take one. A SELECT is bound once before
//! it runs (an UPDATE or DELETE too), so it is planned as the operator (an index serves `<->`); what
//! is not bound then is reached when it is computed.

use alloc::vec::Vec;

use spg_sql::ast::{Expr, SelectStatement, Statement};
use spg_storage::{Catalog, ColumnSchema, DataType};

use super::symbol;

/// The built-in operator `name` stands for, over `left` and `right`, whose
/// types `typed` gives where it can.
pub(crate) fn builtin_for(
    cat: &Catalog,
    name: &str,
    left: Option<&Expr>,
    right: &Expr,
    typed: &dyn Fn(&Expr) -> Option<DataType>,
) -> Option<Expr> {
    use crate::system_catalog::extension_types::{extension_of, type_of};
    if !spg_sql::namespace::is_qualified(name) {
        return None;
    }
    let schema = spg_sql::namespace::schema_of(name);
    // the extension an operand's type is of; its types work uninstalled too
    let extension = |e: &Expr| {
        let elem = match typed(e)? {
            DataType::ElemArray(a) => a.scalar(),
            other => other,
        };
        extension_of(type_of(elem)?)
    };
    let sym = symbol(name);
    if schema == "pg_catalog" {
        return catalog_operator(sym, left, right, &|e| extension(e).is_some(), typed);
    }
    let of_extension = |e: &Expr| {
        let ext = extension(e)?;
        cat.extensions().get(ext).filter(|s| *s == schema)
    };
    if left.and_then(of_extension).is_none() && of_extension(right).is_none() {
        return None;
    }
    template(sym, left, right)
}

/// `OPERATOR(pg_catalog.op)`: the built-in, which no operand of an
/// extension's type reaches (`hstore pg_catalog.-> unknown` does not exist),
/// save `||`, whose `anynonarray || text` reads such a value as text beside
/// an untyped or text operand.
fn catalog_operator(
    sym: &str,
    left: Option<&Expr>,
    right: &Expr,
    extension: &dyn Fn(&Expr) -> bool,
    typed: &dyn Fn(&Expr) -> Option<DataType>,
) -> Option<Expr> {
    let (l_ext, r_ext) = (left.is_some_and(extension), extension(right));
    if !l_ext && !r_ext {
        return template(sym, left, right);
    }
    let left = left?;
    let textual = |e: &Expr| {
        matches!(e, Expr::Literal(spg_sql::ast::Literal::String(_)))
            || matches!(typed(e), Some(DataType::Text))
    };
    let as_text = |e: &Expr| Expr::Cast {
        expr: alloc::boxed::Box::new(e.clone()),
        target: spg_sql::ast::CastTarget::Text,
    };
    match (sym, l_ext, r_ext) {
        ("||", true, false) if textual(right) => template(sym, Some(&as_text(left)), right),
        ("||", false, true) if textual(left) => template(sym, Some(left), &as_text(right)),
        _ => None,
    }
}

/// `OPERATOR(pg_catalog.op)` as the built-in it names, as a catalog shows it
/// (`(j -> 'a'::text)`): over an extension's operand it was refused.
pub(crate) fn catalog_builtin(name: &str, left: Option<&Expr>, right: &Expr) -> Option<Expr> {
    let catalog = spg_sql::namespace::is_qualified(name)
        && spg_sql::namespace::schema_of(name) == "pg_catalog";
    catalog
        .then(|| template(symbol(name), left, right))
        .flatten()
}

/// `left sym right` (or `sym right`) as the parser reads the built-in.
fn template(sym: &str, left: Option<&Expr>, right: &Expr) -> Option<Expr> {
    let text = match left {
        Some(_) => alloc::format!("l {sym} r"),
        None => alloc::format!("{sym} r"),
    };
    let mut e = spg_sql::parser::parse_expression(&text).ok()?;
    // first the template's own two columns take names no identifier can
    // have (a NUL), as the walk goes on into what then replaces them
    each_node(&mut e, &mut |n| {
        if let Expr::Column(c) = n {
            c.name.insert(0, '\0');
        }
    });
    each_node(&mut e, &mut |n| {
        if let Expr::Column(c) = n {
            match (c.name.as_str(), left) {
                ("\0l", Some(l)) => *n = l.clone(),
                ("\0r", _) => *n = right.clone(),
                _ => {}
            }
        }
    });
    Some(e)
}

fn each_node(e: &mut Expr, f: &mut dyn FnMut(&mut Expr)) {
    let Ok(()) = e.for_each_node_mut::<core::convert::Infallible>(
        &mut |n| {
            f(n);
            Ok(())
        },
        &mut |_| Ok(()),
    );
}

/// Bind each such `OPERATOR(s.op)` of a SELECT, UPDATE or DELETE and its
/// subqueries, typing a column by the tables the statement reads.
pub(crate) fn bind_statement(cat: &Catalog, stmt: &mut Statement) {
    if cat.extensions().keys().next().is_none() {
        return;
    }
    let target = |t: &str| {
        cat.get(t)
            .map(|t| t.schema().columns.clone())
            .unwrap_or_default()
    };
    let _ = match stmt {
        Statement::Select(s) => {
            bind_select(cat, s);
            Ok(())
        }
        Statement::Update(u) => {
            let cols = target(&u.table);
            crate::substitute::walk_update_exprs_mut(u, &mut |e| {
                bind_expr(cat, &cols, e);
                Ok(())
            })
        }
        Statement::Delete(d) => {
            let cols = target(&d.table);
            crate::substitute::walk_delete_exprs_mut(d, &mut |e| {
                bind_expr(cat, &cols, e);
                Ok(())
            })
        }
        _ => Ok(()),
    };
}

fn bind_select(cat: &Catalog, s: &mut SelectStatement) {
    let cols = from_columns(cat, s);
    let _ = crate::substitute::walk_select_exprs_mut(s, &mut |e| {
        bind_expr(cat, &cols, e);
        Ok(())
    });
}

fn bind_expr(cat: &Catalog, cols: &[ColumnSchema], e: &mut Expr) {
    let typed = |e: &Expr| crate::describe::describe_expr_type(e, cols);
    let Ok(()) = e.for_each_node_mut::<core::convert::Infallible>(
        &mut |n| {
            if let Expr::UserOperator {
                name, left, right, ..
            } = n
                && let Some(b) = builtin_for(cat, name, left.as_deref(), right, &typed)
            {
                *n = b;
            }
            Ok(())
        },
        &mut |sub| {
            bind_select(cat, sub);
            Ok(())
        },
    );
}

/// The columns of the tables `s` reads, each as `t.c` under the name or
/// alias the FROM gives its table, as a qualified reference is described.
pub(crate) fn from_columns(cat: &Catalog, s: &SelectStatement) -> Vec<ColumnSchema> {
    let Some(from) = &s.from else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for t in core::iter::once(&from.primary).chain(from.joins.iter().map(|j| &j.table)) {
        // a name a definition's display wrote out with `public` too
        let canonical = || {
            use spg_sql::namespace::{bare_of, qualified_key, schema_of};
            cat.get(&qualified_key(schema_of(&t.name), bare_of(&t.name)))
        };
        let Some(table) = cat.get(&t.name).or_else(canonical) else {
            continue;
        };
        let qualifier = t
            .alias
            .clone()
            .unwrap_or_else(|| alloc::string::String::from(spg_sql::namespace::bare_of(&t.name)));
        for c in &table.schema().columns {
            let mut c = c.clone();
            c.name = alloc::format!("{qualifier}.{}", c.name);
            out.push(c);
        }
    }
    out
}
