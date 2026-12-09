//! The parts of a statement beside the expressions its walker visits:
//! WITH queries, the tables a data-modifying one writes, and the FROM of
//! an UPDATE or the USING of a DELETE.

use alloc::string::String;

use spg_sql::ast::{
    Cte, CteBody, Expr, MergeStatement, SelectStatement, TableRef, UpdateFromSources,
};

/// What a statement holds beside the expressions its walker visits: each
/// WITH query, the query an INSERT or a MERGE in a WITH reads, and the
/// FROM of an UPDATE or the USING of a DELETE.
pub(super) fn each_dml_part(
    ctes: &mut [Cte],
    from: Option<&mut UpdateFromSources>,
    select: &mut dyn FnMut(&mut SelectStatement),
    table: &mut dyn FnMut(&mut TableRef),
    on: &mut dyn FnMut(&mut Expr),
) {
    each_dml_part_named(ctes, from, select, table, on, &mut |_| {});
}

/// [`each_dml_part`], each table a WITH query writes, and a MERGE's
/// source table, handed to `target` by name.
pub(super) fn each_dml_part_named(
    ctes: &mut [Cte],
    from: Option<&mut UpdateFromSources>,
    select: &mut dyn FnMut(&mut SelectStatement),
    table: &mut dyn FnMut(&mut TableRef),
    on: &mut dyn FnMut(&mut Expr),
    target: &mut dyn FnMut(&mut String),
) {
    for c in ctes {
        match &mut c.body {
            CteBody::Select(q) => select(q),
            CteBody::Insert(i) => {
                target(&mut i.table);
                each_dml_part_named(&mut i.ctes, None, select, table, on, target);
                if let Some(q) = &mut i.select_source {
                    select(q);
                }
            }
            CteBody::Update(u) => {
                target(&mut u.table);
                let from = u.from_sources.as_deref_mut();
                each_dml_part_named(&mut u.ctes, from, select, table, on, target);
            }
            CteBody::Delete(d) => {
                target(&mut d.table);
                let from = d.using.as_deref_mut();
                each_dml_part_named(&mut d.ctes, from, select, table, on, target);
            }
            CteBody::Merge(m) => {
                merge_tables(m, target);
                each_dml_part_named(&mut m.ctes, None, select, table, on, target);
                if let Some(q) = &mut m.source_select {
                    select(q);
                }
            }
        }
    }
    if let Some(src) = from {
        table(&mut src.from.primary);
        for j in &mut src.from.joins {
            table(&mut j.table);
            if let Some(e) = &mut j.on {
                on(e);
            }
        }
    }
}

/// A MERGE's target, and its source when that is a table.
pub(super) fn merge_tables(m: &mut MergeStatement, target: &mut dyn FnMut(&mut String)) {
    target(&mut m.target);
    if m.source_select.is_none() {
        target(&mut m.source);
    }
}
