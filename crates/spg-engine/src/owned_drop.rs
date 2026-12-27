//! `DROP OWNED BY`: the objects a role owns in this database dropped, each
//! kind through its own `DROP`, and every privilege granted to the role
//! revoked. The objects that depend on them are reported as PostgreSQL
//! reports them for the whole set: in the order the owned objects were
//! created, one refusal or one cascade notice.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::RoutineKind;
use spg_sql::namespace::written_key;
use spg_storage::{NonTableKind, OidClass};

use crate::{Engine, EngineError};

/// An owned object, as its own `DROP` takes it.
enum Owned {
    View(String),
    MatView(String),
    Table(String),
    Sequence(String),
    /// name, argument types as its `DROP` takes them, and as a dependency
    /// line spells it
    Aggregate(String, Vec<String>, String),
    Function(String, Vec<String>, String),
    Type(String),
    Domain(String),
    Schema(String),
    LargeObject(u32),
    Publication(String),
}

impl Owned {
    /// How PostgreSQL names it in a dependency line.
    fn described(&self) -> String {
        match self {
            Self::View(k) => alloc::format!("view {k}"),
            Self::MatView(k) => alloc::format!("materialized view {k}"),
            Self::Table(k) => alloc::format!("table {k}"),
            Self::Sequence(k) => alloc::format!("sequence {k}"),
            Self::Aggregate(.., shown) | Self::Function(.., shown) => shown.clone(),
            Self::Type(k) | Self::Domain(k) => alloc::format!("type {k}"),
            Self::Schema(k) => alloc::format!("schema {k}"),
            Self::LargeObject(oid) => alloc::format!("large object {oid}"),
            Self::Publication(k) => alloc::format!("publication {k}"),
        }
    }
}

impl Engine {
    pub(crate) fn drop_owned(&mut self, role: &str, cascade: bool) -> Result<(), EngineError> {
        let owned = self.owned_by(role);
        let own: Vec<String> = owned.iter().map(|(_, o)| o.described()).collect();
        // each dropped on its own and with CASCADE, so what depends on it is
        // known, dependents first by kind (a view before its table)
        let mut found: Vec<(u32, String, Vec<String>)> = Vec::new();
        let mut bodies = None;
        for (oid, item) in owned {
            let (dropped, mut raised) = self.notices_of(|e| e.drop_one_owned(&item, &mut bodies));
            if let Err(e) = dropped {
                self.sess_mut().pending_notices.append(&mut raised);
                return Err(e);
            }
            let mut dependents = Vec::new();
            for n in raised {
                // one owned object gone with another is not reported, and
                // its own drop then finds nothing
                match cascaded(&n.message) {
                    Some(lines) => {
                        dependents.extend(lines.into_iter().filter(|l| !own.contains(l)))
                    }
                    None if n.message.ends_with("does not exist, skipping") => {}
                    None => self.sess_mut().pending_notices.push(n),
                }
            }
            if !dependents.is_empty() {
                found.push((oid, item.described(), dependents));
            }
        }
        found.sort_by_key(|(oid, ..)| *oid);
        let pairs = found
            .iter()
            .flat_map(|(_, of, deps)| deps.iter().map(move |d| (d, of)));
        if cascade {
            let lines: Vec<String> = pairs
                .map(|(d, _)| alloc::format!("drop cascades to {d}"))
                .collect();
            match lines.as_slice() {
                [] => {}
                [one] => self.notice(one.clone()),
                many => self.notice(alloc::format!(
                    "drop cascades to {} other objects\nDETAIL:  {}",
                    many.len(),
                    many.join("\n")
                )),
            }
        } else {
            let lines: Vec<String> = pairs
                .map(|(d, of)| alloc::format!("{d} depends on {of}"))
                .collect();
            if !lines.is_empty() {
                return Err(EngineError::Raised {
                    sqlstate: alloc::borrow::Cow::Borrowed("2BP01"),
                    message: spg_sql::namespace::shown_keys(alloc::format!(
                        "cannot drop desired object(s) because other objects depend on them\n\
                         DETAIL:  {}\nHINT:  Use DROP ... CASCADE to drop the dependent objects too.",
                        lines.join("\n")
                    )),
                });
            }
        }
        self.active_catalog_mut().revoke_role_grants(role);
        Ok(())
    }

    /// What `role` owns, as `(classid, objid, 0)`.
    pub(crate) fn owned_addresses(&self, role: &str) -> Vec<(i64, i64, i32)> {
        let classed = |(oid, item): (u32, Owned)| {
            let class = match item {
                Owned::View(_) | Owned::MatView(_) | Owned::Table(_) | Owned::Sequence(_) => 1259,
                Owned::Aggregate(..) | Owned::Function(..) => 1255,
                Owned::Type(_) | Owned::Domain(_) => 1247,
                Owned::Schema(_) => 2615,
                Owned::LargeObject(_) => 2613,
                Owned::Publication(_) => 6104,
            };
            (class, i64::from(oid), 0)
        };
        self.owned_by(role).into_iter().map(classed).collect()
    }

    /// What `role` owns, in the order the drops take it, each with its oid.
    fn owned_by(&self, role: &str) -> Vec<(u32, Owned)> {
        let owns = |o: Option<&str>| o.is_some_and(|o| o.eq_ignore_ascii_case(role));
        let cat = self.active_catalog();
        let oid = |class: OidClass, key: &str| cat.oid_of(class, key).unwrap_or(u32::MAX);
        let mut out: Vec<(u32, Owned)> = Vec::new();
        for k in cat.views_here() {
            if owns(cat.object_owner(NonTableKind::View, k)) {
                out.push((oid(OidClass::View, k), Owned::View(k.clone())));
            }
        }
        let mut tables = Vec::new();
        for k in cat.table_names() {
            if cat
                .get(&k)
                .is_some_and(|t| owns(t.schema().owner.as_deref()))
            {
                let o = oid(OidClass::Table, &k);
                if cat.materialized_views().contains_key(&k) {
                    out.push((o, Owned::MatView(k)));
                } else {
                    tables.push((o, Owned::Table(k)));
                }
            }
        }
        out.extend(tables);
        for (k, d) in (cat.sequences_all().iter()).filter(|(k, _)| cat.in_current_database(k)) {
            if owns(d.owner.as_deref()) {
                out.push((oid(OidClass::Sequence, k), Owned::Sequence(k.clone())));
            }
        }
        let types =
            |repr: &str| spg_storage::function_arg_types(&spg_storage::signature::input_args(repr));
        for a in cat.aggregates().filter(|a| owns(a.owner.as_deref())) {
            let args = types(&a.args_repr);
            let shown = alloc::format!("function {}", self.aggregate_shown(&a.key()));
            out.push((u32::MAX, Owned::Aggregate(a.name.clone(), args, shown)));
        }
        for (k, f) in cat.functions_here() {
            if owns(f.owner.as_deref()) {
                let args = types(&f.args_repr);
                let shown = crate::ddl::body_collations::routine_shown(cat, f);
                out.push((
                    oid(OidClass::Function, k),
                    Owned::Function(f.name.clone(), args, shown),
                ));
            }
        }
        let of_kind = |kind: NonTableKind, k: &String| owns(cat.object_owner(kind, k));
        for k in cat
            .enum_types()
            .keys()
            .filter(|k| of_kind(NonTableKind::EnumType, k))
        {
            out.push((oid(OidClass::Type, k), Owned::Type(k.clone())));
        }
        for k in cat
            .composite_types()
            .keys()
            .filter(|k| of_kind(NonTableKind::CompositeType, k))
        {
            out.push((oid(OidClass::Type, k), Owned::Type(k.clone())));
        }
        for k in cat
            .domain_types()
            .keys()
            .filter(|k| of_kind(NonTableKind::DomainType, k))
        {
            out.push((oid(OidClass::Type, k), Owned::Domain(k.clone())));
        }
        for s in cat
            .user_schemas()
            .iter()
            .filter(|s| owns(cat.schema_owner(s)))
        {
            out.push((
                cat.schema_oid(s).unwrap_or(u32::MAX),
                Owned::Schema(s.clone()),
            ));
        }
        for (lo, _) in cat.large_objects() {
            if owns(cat.object_owner(NonTableKind::LargeObject, &cat.large_object_owner_key(lo))) {
                out.push((lo, Owned::LargeObject(lo)));
            }
        }
        for p in cat.publications() {
            if owns(cat.publication_owner(&p.name)) {
                out.push((u32::MAX, Owned::Publication(p.name.clone())));
            }
        }
        out
    }

    fn drop_one_owned(
        &mut self,
        item: &Owned,
        bodies: &mut crate::ddl::view_dependents::Bodies,
    ) -> Result<crate::QueryResult, EngineError> {
        let one = |k: &String| alloc::vec![k.clone()];
        match item {
            Owned::View(k) => self.drop_views(&one(k), true, true, bodies),
            Owned::MatView(k) => self.exec_drop_materialized_view(&one(k), true),
            Owned::Table(k) => self.exec_drop_table(one(k), false, true, true),
            Owned::Sequence(k) => self.exec_drop_sequence(&one(k), true, true),
            Owned::Aggregate(n, a, _) => {
                self.exec_drop_aggregates(&[(n.clone(), a.clone())], true, true)
            }
            Owned::Function(n, a, _) => self.exec_drop_function(
                RoutineKind::Function,
                &[(written_key(n), Some(a.clone()))],
                true,
                true,
            ),
            Owned::Type(k) => self.exec_drop_type(&one(k), true, true),
            Owned::Domain(k) => self.exec_drop_domain(&one(k), true, true),
            Owned::Schema(k) => self.exec_drop_schema(&one(k), true, true),
            Owned::LargeObject(oid) => {
                self.active_catalog_mut().unlink_large_object(*oid);
                self.forget_large_object(*oid);
                Ok(crate::QueryResult::CommandOk {
                    affected: 0,
                    modified_catalog: true,
                })
            }
            Owned::Publication(k) => self.exec_drop_publication(k, true),
        }
    }
}

/// The objects a `DROP … CASCADE` notice names, or `None` for another notice.
fn cascaded(message: &str) -> Option<Vec<String>> {
    const ONE: &str = "drop cascades to ";
    let rest = message.strip_prefix(ONE)?;
    match rest.split_once("\nDETAIL:  ") {
        Some((_, list)) => Some(
            list.lines()
                .filter_map(|l| l.strip_prefix(ONE))
                .map(String::from)
                .collect(),
        ),
        None => Some(alloc::vec![String::from(rest)]),
    }
}
