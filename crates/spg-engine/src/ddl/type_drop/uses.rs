//! What uses a type, for `DROP TYPE`: columns, composite fields, domains
//! and the views that cast to the type or read a column of it, each level
//! in the order it was made.

use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::TypeUse;

use super::Dependent;
use crate::Engine;
use crate::ddl::body_collations::BodyIndex;
use crate::ddl::sequence_drop::shown_relation;
use crate::reg_names::visible_type;

impl Engine {
    /// What uses the type `on`, depth first and each level in the order it
    /// was made, as PostgreSQL lists it: a domain's own uses follow it.
    ///
    /// A function using both the type and a domain over it is listed once,
    /// under the type: PostgreSQL walks the type's own dependents the last
    /// made first, and the function, made after the domain, comes first.
    pub(super) fn collect_type_uses(
        &self,
        on: &str,
        uses: &mut Vec<(Dependent, String)>,
        bodies: &BodyIndex,
    ) {
        self.collect_uses_of(on, uses, bodies);
        let mut at = uses.len();
        while at > 0 {
            at -= 1;
            let later = |(u, _): &(Dependent, String)| matches!((u, &uses[at].0), (Dependent::Function(a), Dependent::Function(b)) if a == b);
            if uses[at + 1..].iter().any(later) {
                uses.remove(at);
            }
        }
    }

    fn collect_uses_of(&self, on: &str, uses: &mut Vec<(Dependent, String)>, bodies: &BodyIndex) {
        let cat = self.active_catalog();
        // a range type's multirange goes with it, and the multirange's uses come first
        if let Some((def, false)) = cat.range_type_of(on) {
            self.collect_uses_of(&def.multirange, uses, bodies);
        }
        // a temporary relation's number is placed among the catalog's
        let order = |oid: Option<i64>| {
            let oid = oid.and_then(|o| u32::try_from(o).ok());
            oid.map_or((u32::MAX, u32::MAX), |o| cat.made_order(o))
        };
        let made = |u: &TypeUse| match u {
            TypeUse::Column { table, .. } => order(crate::system_catalog::relation_oid(cat, table)),
            TypeUse::Field { composite: k, .. } | TypeUse::Domain { domain: k } => {
                order(cat.oid_of(spg_storage::OidClass::Type, k).map(i64::from))
            }
        };
        // the type's array's uses come first, as PostgreSQL lists them
        let mut level: Vec<(bool, (u32, u32), Dependent)> = cat
            .type_uses(on)
            .into_iter()
            // a materialized view's stored column is the view's, listed below
            .filter(|u| {
                !matches!(u, TypeUse::Column { table, .. }
                    if cat.materialized_views().contains_key(table))
            })
            .map(|u| {
                (
                    !self.used_as(&u, on).ends_with("[]"),
                    made(&u),
                    Dependent::Type(u),
                )
            })
            .collect();
        // a view casting to the type, in the order it was made among the rest
        for (view, _, materialized) in self.views_casting_to(on, None) {
            let oid = order(crate::system_catalog::relation_oid(cat, &view));
            level.push((true, oid, Dependent::View(view, materialized)));
        }
        // a signature names a temporary relation's row type by its bare name
        let mut functions = cat.functions_using_type(on);
        if let Some((_, bare)) = on
            .strip_prefix("__spg_temp_")
            .and_then(|r| r.split_once("__"))
        {
            let reaches = |k: &String| {
                let Some(f) = cat.functions().get(k) else {
                    return false;
                };
                let types = crate::system_catalog::canonical_arg_types(&f.args_repr);
                let returns = f.returns.trim();
                let returns = returns.strip_prefix("SETOF ").unwrap_or(returns);
                types.split(',').chain([returns]).any(|t| {
                    let t = t.trim().trim_end_matches("[]");
                    t.strip_prefix("pg_temp.")
                        .unwrap_or(t)
                        .eq_ignore_ascii_case(bare)
                        && crate::system_catalog::proc_args::stored_relation(cat, t).as_deref()
                            == Some(on)
                })
            };
            let written = alloc::format!("pg_temp.{bare}");
            let bare_uses = cat.functions_using_type(bare).into_iter();
            let bare_uses = bare_uses.chain(cat.functions_using_type(&written));
            let more: Vec<_> = bare_uses
                .filter(|(k, _)| reaches(k) && !functions.iter().any(|(f, _)| f == k))
                .collect();
            functions.extend(more);
        }
        // a routine whose body holds a value of the type, among the rest in
        // the order they were made
        for (f, array) in self.routines_using_type(on, bodies) {
            if !functions.iter().any(|(g, _)| *g == f) {
                functions.push((f, array));
            }
        }
        let named = type_shown(cat, on);
        // a function, in the order it was made among the rest
        for (function, array) in functions {
            let oid = cat.oid_of(spg_storage::OidClass::Function, &function);
            let oid = order(oid.map(i64::from));
            level.push((!array, oid, Dependent::Function(function)));
        }
        level.sort_by_key(|(plain, made, _)| (*plain, *made));
        let direct: Vec<String> = level
            .iter()
            .filter_map(|(.., d)| match d {
                Dependent::View(v, _) => Some(v.clone()),
                _ => None,
            })
            .collect();
        for (plain, _, d) in level {
            let shown = match &d {
                Dependent::Type(u) => self.used_as(u, on),
                Dependent::Function(_) => {
                    alloc::format!("{named}{}", if plain { "" } else { "[]" })
                }
                _ => type_shown(cat, on),
            };
            let domain = match &d {
                Dependent::Type(TypeUse::Domain { domain }) => Some(domain.clone()),
                _ => None,
            };
            let readers = match &d {
                Dependent::Type(TypeUse::Column { table, column }) => {
                    let on =
                        alloc::format!("column {column} of table {}", shown_relation(cat, table));
                    let views = self.views_reading(table, column);
                    views.into_iter().map(|(k, v)| (v, k, on.clone())).collect()
                }
                _ => Vec::new(),
            };
            uses.push((d, alloc::format!("type {shown}")));
            for (view, kind, on) in readers {
                let listed =
                    |(u, _): &(Dependent, String)| matches!(u, Dependent::View(v, _) if *v == view);
                // a view this level lists for itself is listed there
                if !uses.iter().any(listed) && !direct.contains(&view) {
                    uses.push((Dependent::View(view, kind == "materialized view"), on));
                }
            }
            if let Some(d) = domain {
                self.collect_uses_of(&d, uses, bodies);
            }
        }
        for (s, t) in self.casts_on_type(on) {
            uses.push((
                Dependent::Cast(s, t),
                alloc::format!("type {}", type_shown(cat, on)),
            ));
        }
        for k in self.operators_on_type(on) {
            uses.push((
                Dependent::Operator(k),
                alloc::format!("type {}", type_shown(cat, on)),
            ));
        }
    }

    /// The type a use depends on as PostgreSQL names it: a column of the
    /// type's array depends on the array type.
    fn used_as(&self, u: &TypeUse, on: &str) -> String {
        let cat = self.active_catalog();
        let array = match u {
            TypeUse::Column { table, column } => cat
                .get(table)
                .and_then(|t| {
                    t.schema()
                        .columns
                        .iter()
                        .find(|c| &c.name == column)
                        .cloned()
                })
                .and_then(|c| crate::user_type_arrays::column_user_type(cat, &c).map(|(_, a)| a))
                .unwrap_or(false),
            _ => false,
        };
        alloc::format!("{}{}", type_shown(cat, on), if array { "[]" } else { "" })
    }
}

/// The type `on` as a refusal names it: a temporary table's row type by
/// the name that reaches it, never by the key it is stored under.
fn type_shown(cat: &spg_storage::Catalog, on: &str) -> String {
    if on.starts_with("__spg_temp_") {
        crate::user_type_arrays::typeof_shown(cat, on)
    } else {
        visible_type(cat, on)
    }
}
