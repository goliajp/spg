//! The relations a MERGE writes, at the top or in a WITH clause, bound
//! like any other statement's.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{Cte, CteBody, MergeStatement};

use super::{in_public, written_public};

/// `m`'s target, and its source unless that is one of the queries named
/// in `outer` or in its own WITH clause. A source written `public.t` is
/// `public`'s relation whatever query has the name.
pub(super) fn merge<'a>(
    m: &'a mut MergeStatement,
    outer: &[String],
    rel: &mut Vec<&'a mut String>,
) {
    let mut seen = outer.to_vec();
    seen.extend(m.ctes.iter().map(|c| c.name.clone()));
    in_ctes(&mut m.ctes, outer, rel);
    rel.push(&mut m.target);
    if m.source_select.is_some() || seen.contains(&m.source) {
        return;
    }
    // the bare name `public.t` is bound to would be the query's
    if let Some(bare) = written_public(&m.source)
        && seen.iter().any(|name| name == bare)
    {
        m.source = in_public(bare);
        return;
    }
    rel.push(&mut m.source);
}

/// Each MERGE body of `ctes`: one sees the queries before it, and under
/// RECURSIVE all of them.
pub(super) fn in_ctes<'a>(ctes: &'a mut [Cte], outer: &[String], rel: &mut Vec<&'a mut String>) {
    let recursive = ctes.first().is_some_and(|c| c.recursive);
    let names: Vec<String> = ctes.iter().map(|c| c.name.clone()).collect();
    for (k, cte) in ctes.iter_mut().enumerate() {
        let CteBody::Merge(m) = &mut cte.body else {
            continue;
        };
        let mut visible = outer.to_vec();
        visible.extend_from_slice(if recursive { &names } else { &names[..k] });
        merge(m, &visible, rel);
    }
}
