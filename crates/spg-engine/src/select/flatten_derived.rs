//! A simple derived table pulled up into the query that reads it, as
//! PostgreSQL pulls one up, so the stored table's indexes serve it.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{Expr, SelectStatement, TableRef};

/// v7.39 (round 727) — PG-style pull-up of a SIMPLE derived table:
/// `SELECT … FROM (SELECT <bare columns> FROM t [WHERE …]) q …`
/// rewrites to `SELECT …' FROM t [WHERE inner AND outer'] …` with every
/// reference to q's output columns substituted by the underlying column.
///
/// Admission is deliberately narrow — anything that changes cardinality,
/// order, or scope stays on the materialising path:
/// * outer: no CTEs / unions / DISTINCT [ON] / windows, single derived
///   FROM with no ordinality or positional column aliases, and no
///   subquery anywhere its expressions (an inner scope could reference
///   q too — descending is a later knife);
/// * inner: one stored table, bare-column projection only, no
///   CTE/union/DISTINCT/GROUP/HAVING/ORDER/LIMIT/OFFSET/windows/locking;
/// * every outer column reference must resolve inside q's output list —
///   a name that does not is an ERROR today, and flattening would
///   silently legalise it against the base table.
pub(super) fn try_flatten_derived(
    stmt: &SelectStatement,
    primary: &TableRef,
    cat: &spg_storage::Catalog,
) -> Option<(SelectStatement, bool)> {
    use spg_sql::ast::SelectItem;
    let inner = primary.lateral_subquery.as_deref()?;
    // Outer shape.
    if !stmt.ctes.is_empty()
        || !stmt.unions.is_empty()
        || stmt.distinct
        || !stmt.distinct_on.is_empty()
        || !stmt.window_check_exprs.is_empty()
        || stmt.locking.is_some()
        || primary.with_ordinality
        // a release before 9.2.0 let a position past the columns of a `*` stand
        || crate::replay_mode::older_release()
            && !stmt.order_by.is_empty()
            && (stmt.items.iter()).any(|i| !matches!(i, SelectItem::Expr { .. }))
    {
        return None;
    }
    // Inner shape.
    if !inner.ctes.is_empty()
        || !inner.unions.is_empty()
        || inner.distinct
        || !inner.distinct_on.is_empty()
        || inner.group_by.is_some()
        || inner.group_by_all
        || inner.having.is_some()
        || !inner.order_by.is_empty()
        || inner.limit.is_some()
        || inner.offset.is_some()
        || !inner.window_check_exprs.is_empty()
        || inner.locking.is_some()
    {
        return None;
    }
    let ifrom = inner.from.as_ref()?;
    let it = &ifrom.primary;
    if !ifrom.joins.is_empty()
        || it.name.is_empty()
        || it.lateral_subquery.is_some()
        || it.unnest_expr.is_some()
        || it.generate_series_args.is_some()
        || it.as_of_segment.is_some()
        || it.jsonb_each_text_arg.is_some()
        || it.table_fn_call.is_some()
        || it.rows_from.is_some()
        || it.json_table.is_some()
        || it.xml_table.is_some()
        || it.with_ordinality
        || !it.unnest_column_aliases.is_empty()
    {
        return None;
    }
    if inner.where_.as_ref().is_some_and(crate::expr_has_subquery) {
        return None;
    }
    // The output map: q's visible name -> the underlying column.
    let inner_alias = it.alias.clone().unwrap_or_else(|| it.name.clone());
    let mut map: alloc::collections::BTreeMap<String, (spg_sql::ast::ColumnName, String)> =
        alloc::collections::BTreeMap::new();
    // q's columns in order, as `*` lists them: its column list renames the leading ones
    let mut listed: Vec<(spg_sql::ast::ColumnName, String)> = Vec::new();
    // an inner `*` is the stored table's columns
    let star_items: Vec<SelectItem>;
    let inner_items = match inner.items.as_slice() {
        [SelectItem::Wildcard] => {
            let table = cat.get_written(&it.name, it.qualified)?;
            let column = |c: &spg_storage::ColumnSchema| SelectItem::Expr {
                expr: Expr::Column(spg_sql::ast::ColumnName {
                    qualifier: None,
                    name: c.name.clone(),
                    token: spg_sql::ast::SrcToken::NONE,
                }),
                alias: None,
            };
            star_items = table.schema().columns.iter().map(column).collect();
            &star_items
        }
        items => items,
    };
    if primary.unnest_column_aliases.len() > inner_items.len() {
        return None;
    }
    for (i, item) in inner_items.iter().enumerate() {
        let SelectItem::Expr { expr, alias } = item else {
            return None;
        };
        let Expr::Column(c) = expr else {
            return None;
        };
        if let Some(q) = c.qualifier.as_deref()
            && !q.eq_ignore_ascii_case(&inner_alias)
        {
            return None;
        }
        let renamed = primary.unnest_column_aliases.get(i);
        let out_name = renamed.or(alias.as_ref()).unwrap_or(&c.name).clone();
        listed.push((c.clone(), out_name.clone()));
        // A duplicated output name would make substitution ambiguous.
        if map
            .insert(out_name.to_ascii_lowercase(), (c.clone(), out_name))
            .is_some()
        {
            return None;
        }
    }
    if map.is_empty() {
        return None;
    }
    // a relation renamed by a column list keeps its system columns
    if primary.renamed_relation {
        for sys in crate::select::SYSTEM_COLUMNS {
            let column = spg_sql::ast::ColumnName {
                qualifier: None,
                name: String::from(sys),
                token: spg_sql::ast::SrcToken::NONE,
            };
            map.entry(String::from(sys))
                .or_insert((column, String::from(sys)));
        }
    }
    let derived_alias = primary
        .alias
        .clone()
        .unwrap_or_else(|| primary.name.clone())
        .to_ascii_lowercase();
    // substitute in a clone; bail on the first reference the map cannot answer
    let mut out = stmt.clone();
    let ok = core::cell::Cell::new(true);
    let read = core::cell::RefCell::new(alloc::collections::BTreeSet::new());
    let mut subst = |e: &mut Expr| -> bool {
        match e {
            Expr::Column(c) => {
                match c.qualifier.as_deref() {
                    Some(q) if q.eq_ignore_ascii_case(&derived_alias) => {}
                    None => {}
                    Some(_) => {
                        ok.set(false);
                        return true;
                    }
                }
                match map.get(&c.name.to_ascii_lowercase()) {
                    Some((target, _)) => {
                        read.borrow_mut().insert(c.name.to_ascii_lowercase());
                        *c = target.clone();
                    }
                    None => ok.set(false),
                }
                true
            }
            // Any subquery could reference q from its own scope;
            // descending is a later knife — bail for now.
            Expr::ScalarSubquery(_)
            | Expr::Exists { .. }
            | Expr::InSubquery { .. }
            | Expr::RowInSubquery { .. }
            | Expr::RowCmpSubquery { .. } => {
                ok.set(false);
                true
            }
            _ => false,
        }
    };
    let star = |q: Option<&str>| q.is_none_or(|q| q.eq_ignore_ascii_case(&derived_alias));
    // written as q's own column, which the substitution below reads through
    let column_item = |(_, name): &(spg_sql::ast::ColumnName, String)| SelectItem::Expr {
        expr: Expr::Column(spg_sql::ast::ColumnName {
            qualifier: Some(derived_alias.clone()),
            name: name.clone(),
            token: spg_sql::ast::SrcToken::NONE,
        }),
        alias: Some(name.clone()),
    };
    let mut items = Vec::with_capacity(out.items.len());
    for item in core::mem::take(&mut out.items) {
        match item {
            SelectItem::Wildcard => items.extend(listed.iter().map(column_item)),
            SelectItem::QualifiedWildcard(q) if star(Some(&q)) => {
                items.extend(listed.iter().map(column_item));
            }
            other => items.push(other),
        }
    }
    out.items = items;
    for item in &mut out.items {
        match item {
            SelectItem::Expr { expr, alias } => {
                // `q.uid` keeps its label once it reads the column behind it,
                // spelled as q defines it
                if let (None, Expr::Column(c)) = (&alias, &expr) {
                    let defined = map.get(&c.name.to_ascii_lowercase()).map(|(_, n)| n);
                    *alias = Some(defined.unwrap_or(&c.name).clone());
                }
                crate::expr_analysis::rewrite_nodes_mut(expr, &mut subst);
            }
            // `SELECT * FROM (…) q` means q's columns, in q's order.
            SelectItem::Wildcard | SelectItem::QualifiedWildcard(_) => return None,
        }
    }
    if let Some(w) = &mut out.where_ {
        crate::expr_analysis::rewrite_nodes_mut(w, &mut subst);
    }
    if let Some(gs) = &mut out.group_by {
        for g in gs {
            crate::expr_analysis::rewrite_nodes_mut(g, &mut subst);
        }
    }
    if let Some(h) = &mut out.having {
        crate::expr_analysis::rewrite_nodes_mut(h, &mut subst);
    }
    for o in &mut out.order_by {
        crate::expr_analysis::rewrite_nodes_mut(&mut o.expr, &mut subst);
    }
    for d in &mut out.distinct_on {
        crate::expr_analysis::rewrite_nodes_mut(d, &mut subst);
    }
    if !ok.get() {
        return None;
    }
    // FROM becomes the stored table; the filters conjoin.
    let mut table = it.clone();
    if primary.renamed_relation {
        table.alias.clone_from(&primary.alias);
    }
    out.from = Some(spg_sql::ast::FromClause {
        primary: table,
        joins: Vec::new(),
    });
    out.where_ = match (inner.where_.clone(), out.where_.take()) {
        (Some(a), Some(b)) => Some(Expr::Binary {
            lhs: alloc::boxed::Box::new(a),
            op: spg_sql::ast::BinOp::And,
            rhs: alloc::boxed::Box::new(b),
        }),
        (Some(a), None) => Some(a),
        (None, b) => b,
    };
    // whether the query reads every column q lists, so pulling it up drops none unchecked
    // a stored table's own columns: none of them can be wrong
    let all_read = primary.renamed_relation
        || listed
            .iter()
            .all(|(_, n)| read.borrow().contains(&n.to_ascii_lowercase()));
    Some((out, all_read))
}

/// A SELECT, or an EXPLAINed one, with its one FROM item, a simple derived
/// table, pulled up, before any path runs it.
// kept out of the frame of the statement pre-pass, which nested queries recurse through
#[inline(never)]
pub(crate) fn pull_up(cat: &spg_storage::Catalog, stmt: &mut spg_sql::ast::Statement, mysql: bool) {
    use spg_sql::ast::Statement;
    let s = match stmt {
        Statement::Explain(e) => match e.inner.as_mut() {
            Statement::Select(s) => s,
            _ => return,
        },
        Statement::Select(s) => s,
        _ => return,
    };
    let Some(from) = s.from.as_ref().filter(|f| f.joins.is_empty()) else {
        return;
    };
    if mysql && crate::mysql_number_reads::hex_marks::derived_conditions(s, &from.primary) {
        return;
    }
    // only where nothing q lists goes unread: the checks after this one see
    // the query as written, and a column it drops would escape them
    if let Some((flat, true)) = try_flatten_derived(s, &from.primary, cat) {
        *s = flat;
    }
}
