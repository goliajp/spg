//! The `_RETURN` rule PostgreSQL gives every view and materialized view:
//! its `pg_rewrite` row, and the dependencies recorded on it. The rule,
//! not the view, depends on what the body reads: on each column of a
//! relation it names, or on the relation when it names none of its
//! columns, and on each user function it calls; the rule in turn belongs
//! to its view.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::Statement;
use spg_storage::{Catalog, Row, Value};

use super::{dep_row, relation_oid};

pub(super) mod reads;

/// A view's rule is numbered by its view, in a band no relation reaches.
pub(crate) const VIEW_RULE_OID_BASE: i64 = 1_000_000_000;

const PG_CLASS: i64 = 1259;
const PG_REWRITE: i64 = 2618;
const PG_PROC: i64 = 1255;

/// The view whose `_RETURN` rule `oid` is.
pub(crate) fn view_of_rule(oid: i64) -> Option<i64> {
    oid.checked_sub(VIEW_RULE_OID_BASE).filter(|r| *r > 0)
}

/// Every view and materialized view: its oid and its stored body.
fn views(cat: &Catalog) -> Vec<(i64, &str)> {
    let plain = cat
        .views_all()
        .iter()
        .filter(|(k, _)| cat.listed_name(k).is_some())
        .map(|(k, d)| (k.as_str(), d.body.as_str()));
    let materialized = cat
        .materialized_views()
        .iter()
        .map(|(k, b)| (k.as_str(), b.as_str()));
    // only this database's: another's view is not in this pg_class
    plain
        .chain(materialized)
        .filter(|(k, _)| cat.in_current_database(k))
        .filter_map(|(k, body)| Some((relation_oid(cat, k)?, body)))
        .collect()
}

/// `pg_rewrite`'s `_RETURN` rows.
pub(crate) fn view_rule_rows(cat: &Catalog) -> Vec<Row<'static>> {
    views(cat)
        .into_iter()
        .map(|(view, body)| {
            Row::new(alloc::vec![
                Value::BigInt(VIEW_RULE_OID_BASE + view),
                Value::text("_RETURN"),
                Value::BigInt(view),
                super::char1("1"),
                Value::Char1(b'O'),
                Value::Bool(true),
                Value::text("<>"),
                Value::text(String::from(body)),
            ])
        })
        .collect()
}

/// `pg_depend`'s rows for every `_RETURN` rule.
pub(crate) fn view_rule_depend_rows(cat: &Catalog) -> Vec<Row<'static>> {
    let mut rows = Vec::new();
    for (view, body) in views(cat) {
        let rule = (PG_REWRITE, VIEW_RULE_OID_BASE + view, 0);
        if let Ok(Statement::Select(sel)) =
            spg_sql::parser::parse_statement_with(body, spg_sql::lexer::Dialect::PG)
        {
            let read = reads::reads(cat, &sel);
            for oid in &read.relations {
                if !read.columns.iter().any(|(r, _)| r == oid) {
                    rows.push(dep_row(rule, (PG_CLASS, *oid, 0), "n"));
                }
            }
            for (oid, n) in &read.columns {
                rows.push(dep_row(rule, (PG_CLASS, *oid, *n), "n"));
            }
            for f in called_functions(cat, &sel) {
                rows.push(dep_row(rule, (PG_PROC, f, 0), "n"));
            }
        }
        rows.push(dep_row(rule, (PG_CLASS, view, 0), "i"));
    }
    rows
}

/// The user functions a view's stored body calls, by oid, bound as the
/// body binds them whatever the reader's search path.
fn called_functions(cat: &Catalog, sel: &spg_sql::ast::SelectStatement) -> Vec<i64> {
    let mut out = Vec::new();
    crate::statement_calls::each(sel, &mut |name, args| {
        let called = crate::ddl::function_deps::stored_call_target(cat, name, args, &[]);
        let key = called.and_then(|d| {
            (cat.functions().iter()).find_map(|(k, f)| core::ptr::eq(f, d).then_some(k))
        });
        if let Some(k) = key {
            out.push(super::function_oid_of_key(cat, k));
        }
    });
    out.sort_unstable();
    out.dedup();
    out
}

/// The columns of the relation `key`, with their numbers.
fn relation_attnums(cat: &Catalog, key: &str) -> Vec<(String, i32)> {
    if let Some(t) = cat.get(key) {
        let s = t.schema();
        return (0..s.columns.len())
            .map(|i| (s.columns[i].name.clone(), i32::from(s.attnum_of(i))))
            .collect();
    }
    crate::describe::describe_view_key_columns(cat, key)
        .into_iter()
        .zip(1..)
        .map(|(c, n)| (c.name, n))
        .collect()
}

/// `pg_get_ruledef` of the `_RETURN` rule of `view`: the view's query as
/// `pg_get_viewdef` gives it, under the rule's head; the plain spelling
/// qualifies the view, the pretty one only when it is off the path.
pub(crate) fn view_rule_def(
    view: i64,
    pretty: bool,
    ctx: &crate::eval::EvalContext<'_>,
) -> Result<Value<'static>, crate::eval::EvalError> {
    let Some(cat) = ctx.catalog else {
        return Ok(Value::Null);
    };
    let system = super::builtin_rules::system_view_target(view, pretty);
    let target = if system.is_some() {
        system
    } else if pretty {
        super::relation_oids::relation_display_for_oid(cat, view)
    } else {
        super::relation_oids::relation_key_for_oid(cat, view).map(|key| {
            let q = crate::eval::strings::pg_quote_ident;
            let listed = super::relation_oids::relation_name_for_oid(cat, view).unwrap_or_default();
            alloc::format!("{}.{}", q(spg_sql::namespace::schema_of(&key)), q(&listed))
        })
    };
    let body = crate::eval::functions::apply_function(
        "pg_get_viewdef",
        &[Value::BigInt(view), Value::Bool(pretty)],
        ctx,
    )?;
    Ok(match (target, body) {
        (Some(t), Value::Text(b)) => Value::text(alloc::format!(
            "CREATE RULE \"_RETURN\" AS\n    ON SELECT TO {t} DO INSTEAD {b}"
        )),
        _ => Value::Null,
    })
}
