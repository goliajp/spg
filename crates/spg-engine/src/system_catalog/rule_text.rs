//! One `CREATE RULE` text, shared by `pg_rules.definition` and
//! `pg_get_ruledef`, laid out as PostgreSQL 18.6 lays it out.
//!
//! `DO ` is followed by `INSTEAD ` or by nothing, and each action brings
//! its own lead: a second space before an INSERT, UPDATE or DELETE (so a DO
//! ALSO rule reads `DO  INSERT …`), a new line before a NOTIFY. Several
//! actions go in parentheses, each ended by `;` and a new line. The default
//! form writes the rule's table as `public.<table>`, the pretty one bare.

use super::*;
use spg_sql::ast::{Expr, Literal, Statement};

pub(crate) fn render_rule_def(
    r: &spg_storage::RuleDef,
    qualify: bool,
    cat: Option<(&Catalog, bool)>,
) -> String {
    // `hidden`: the path leaves `public` out, so its objects are written qualified
    let (cat, hidden) = (cat.map(|c| c.0), cat.is_some_and(|c| c.1));
    let quals = cat.filter(|_| hidden);
    let table = crate::qualify::user_object_name(&r.table, qualify);
    let mut def = alloc::format!("CREATE RULE {} AS\n    ON {} TO {table}", r.name, r.event);
    if !r.when_condition.is_empty() {
        // PG gives the qualification its own line, indented by three.
        def.push_str("\n   WHERE ");
        def.push_str(&r.when_condition);
    }
    def.push_str(" DO ");
    if r.instead {
        def.push_str("INSTEAD ");
    }
    // `new` and `old` are rows of the rule's table
    let new_old = cat
        .and_then(|c| columns_of(c, &r.table))
        .unwrap_or_default();
    let actions: Vec<String> = (r.commands.iter())
        .map(|c| action_text(c, cat, quals, &new_old))
        .collect();
    match actions.as_slice() {
        [] if r.instead => def.push_str("NOTHING"),
        [] => def.push_str(" NOTHING"),
        [one] => {
            // a line break leaves no space before it
            if one.starts_with('\n') {
                def.truncate(def.trim_end().len());
            }
            def.push_str(one);
        }
        many => {
            def.push('(');
            for a in many {
                def.push_str(a);
                def.push_str(";\n");
            }
            def.push(')');
        }
    }
    def.push(';');
    def
}

/// The columns of the table `name` names, stored or as written.
fn columns_of(cat: &Catalog, name: &str) -> Option<Vec<ColumnSchema>> {
    let t = cat
        .get(name)
        .or_else(|| cat.get(&cat.stored_relation_key(name)))?;
    Some(t.schema().columns.clone())
}

/// One rule action with its lead, re-deparsed from its parse tree: an
/// INSERT always with its column list, VALUES / WHERE on a new line
/// indented by two, a bare WHERE column qualified by the target table, an
/// untyped string literal given the type of the column it is assigned to.
/// A shape not modelled keeps the stored text.
fn action_text(
    cmd: &str,
    cat: Option<&Catalog>,
    quals: Option<&Catalog>,
    new_old: &[ColumnSchema],
) -> String {
    let Ok(stmt) = spg_sql::parser::parse_stored_statement(cmd) else {
        return alloc::format!(" {cmd}");
    };
    if matches!(stmt, Statement::Notify { .. }) {
        return alloc::format!("\n {stmt}");
    }
    alloc::format!(" {}", statement_text(stmt, cmd, (cat, quals), new_old))
}

/// `quals`: the catalog when `public`'s objects are written qualified.
fn statement_text(
    stmt: Statement,
    cmd: &str,
    (cat, quals): (Option<&Catalog>, Option<&Catalog>),
    new_old: &[ColumnSchema],
) -> String {
    // a target as its regclass prints, so under pg_dump's empty path qualified
    let shown = |t: &str| {
        cat.map_or_else(
            || t.into(),
            |c| crate::partition_walks::shown(c, &c.stored_relation_key(t)),
        )
    };
    let target_cols = |t: &str| cat.and_then(|c| columns_of(c, t)).unwrap_or_default();
    // a bare column is the target's, `new.` and `old.` the rule table's
    let both = |target: &[ColumnSchema]| [target, new_old].concat();
    let bare = spg_sql::namespace::bare_of;
    match stmt {
        Statement::Insert(ins) if ins.ctes.is_empty() => {
            let target = target_cols(&ins.table);
            // unlisted, the columns VALUES gives, in table order
            let width = ins.rows.first().map_or(target.len(), Vec::len);
            let cols = (ins.columns.clone()).or_else(|| {
                (!target.is_empty())
                    .then(|| target.iter().take(width).map(|c| c.name.clone()).collect())
            });
            let Some(cols) = cols else {
                return String::from(cmd);
            };
            let head = alloc::format!("INSERT INTO {} ({})", shown(&ins.table), cols.join(", "));
            if let Some(sel) = &ins.select_source {
                // laid out as a view's, eight further in
                let sel = alloc::format!("{sel}");
                let text = cat.and_then(|c| select_layout(&sel, c, quals, true));
                let text = text.unwrap_or_else(|| alloc::format!(" {sel}"));
                return alloc::format!("{head} {}", text.replace('\n', "\n        "));
            }
            if ins.on_conflict.is_some() || ins.returning.is_some() {
                let rendered = alloc::format!("{ins}");
                let Some(vpos) = rendered.find(" VALUES ") else {
                    return rendered;
                };
                return alloc::format!("{head}\n  VALUES {}", &rendered[vpos + " VALUES ".len()..]);
            }
            let column = |i: usize| {
                cols.get(i)
                    .and_then(|n| target.iter().find(|c| c.name == *n))
            };
            let rows: Vec<String> = (ins.rows.iter())
                .map(|row| {
                    let items: Vec<String> = (row.iter().enumerate())
                        .map(|(i, e)| assigned_text(e, column(i), new_old, (cat, quals)))
                        .collect();
                    alloc::format!("({})", items.join(", "))
                })
                .collect();
            alloc::format!("{head}\n  VALUES {}", rows.join(", "))
        }
        Statement::Update(upd) if upd.ctes.is_empty() => {
            let target = target_cols(&upd.table);
            let cols = both(&target);
            let sets: Vec<String> = (upd.assignments.iter())
                .map(|(c, e)| {
                    let col = target.iter().find(|k| k.name == *c);
                    alloc::format!("{c} = {}", assigned_text(e, col, &cols, (cat, quals)))
                })
                .collect();
            let mut out = alloc::format!("UPDATE {} SET {}", shown(&upd.table), sets.join(", "));
            if let Some(w) = &upd.where_ {
                let w = expr_text(&qualified(w, bare(&upd.table)), &cols, quals);
                out.push_str(&alloc::format!("\n  WHERE {w}"));
            }
            out
        }
        Statement::Delete(del) if del.ctes.is_empty() => {
            let cols = both(&target_cols(&del.table));
            let mut out = alloc::format!("DELETE FROM {}", shown(&del.table));
            if let Some(w) = &del.where_ {
                let w = expr_text(&qualified(w, bare(&del.table)), &cols, quals);
                out.push_str(&alloc::format!("\n  WHERE {w}"));
            }
            out
        }
        Statement::Select(sel) => {
            let sel = alloc::format!("{sel}");
            let text = cat.and_then(|c| select_layout(&sel, c, quals, false));
            text.map_or(sel, |t| String::from(t.strip_prefix(' ').unwrap_or(&t)))
        }
        other => alloc::format!("{other}"),
    }
}

/// A SELECT as a view's is laid out (` SELECT t.a,\n    t.b\n   FROM t`).
fn select_layout(
    sel: &str,
    cat: &Catalog,
    quals: Option<&Catalog>,
    in_subquery: bool,
) -> Option<String> {
    crate::eval::functions::viewdef::rule_select_text(sel, cat, quals, in_subquery)
}

/// `e` as PostgreSQL deparses an expression over `cols`.
fn expr_text(e: &Expr, cols: &[ColumnSchema], quals: Option<&Catalog>) -> String {
    let src = alloc::format!("{e}");
    crate::catalog_deparse::predicate_text(&src, cols, quals).unwrap_or(src)
}

/// `e` assigned to the column `col`: an untyped string literal or NULL is
/// a constant of the column's type (`'x'::text`, `'5'` into an integer `5`,
/// `NULL::integer`), anything else keeps its own type, the assignment cast
/// unwritten.
fn assigned_text(
    e: &Expr,
    col: Option<&ColumnSchema>,
    cols: &[ColumnSchema],
    (cat, quals): (Option<&Catalog>, Option<&Catalog>),
) -> String {
    if matches!(e, Expr::FunctionCall { name, args, .. } if name == "__column_default" && args.is_empty())
    {
        return String::from("DEFAULT");
    }
    let constant = match e {
        Expr::Literal(Literal::String(s)) => alloc::format!("'{}'", s.replace('\'', "''")),
        Expr::Literal(Literal::Null) => String::from("NULL"),
        _ => return expr_text(e, cols, quals),
    };
    let Some(col) = col else {
        return expr_text(e, cols, quals);
    };
    let ty = match (&col.user_enum_type, cat) {
        (Some(key), Some(cat)) => crate::reg_names::visible_type(cat, key),
        (Some(key), None) => key.clone(),
        (None, _) => match col.ty {
            DataType::Varchar(_) => String::from("character varying"),
            DataType::Char(_) => String::from("bpchar"),
            ty => match crate::eval::pg_typeof_name_for_datatype(ty) {
                Some(name) => String::from(name),
                None => return expr_text(e, cols, quals),
            },
        },
    };
    let cast = alloc::format!("{constant}::{ty}");
    crate::catalog_deparse::predicate_text(&cast, cols, None).unwrap_or(cast)
}

/// `e` with every unqualified column reference qualified by `table`, as
/// PG's deparser does once the range table is resolved (`WHERE (r33.id =
/// old.id)`). `new` / `old` keep their own qualifier.
fn qualified(e: &Expr, table: &str) -> Expr {
    let mut e = e.clone();
    let mut stack = alloc::vec![&mut e];
    while let Some(node) = stack.pop() {
        if let Expr::Column(c) = node {
            if c.qualifier.is_none() {
                c.qualifier = Some(String::from(table));
            }
            continue;
        }
        match node {
            Expr::Binary { lhs, rhs, .. } => {
                stack.push(lhs);
                stack.push(rhs);
            }
            Expr::Unary { expr, .. }
            | Expr::IsNull { expr, .. }
            | Expr::BoolTest { expr, .. }
            | Expr::Cast { expr, .. } => stack.push(expr),
            Expr::FunctionCall { args, .. } => stack.extend(args.iter_mut()),
            _ => {}
        }
    }
    e
}
