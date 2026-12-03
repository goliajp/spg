//! What depends on what among the objects a command dropped, and in which
//! order PostgreSQL goes through them.

use alloc::collections::{BTreeMap, BTreeSet};
use alloc::vec::Vec;

use spg_storage::{OidClass, Value};

use super::context::Address;
use crate::Engine;
use crate::system_catalog as sc;
use crate::system_catalog::object_address::{Catalogs, Rows};

pub(super) const PG_CLASS: i64 = 1259;
pub(super) const PG_REWRITE: i64 = 2618;
pub(super) const PG_ATTRDEF: i64 = 2604;
pub(super) const PG_POLICY: i64 = 3256;
pub(super) const PG_TRIGGER: i64 = 2620;
pub(super) const PG_TYPE: i64 = 1247;
pub(super) const PG_CONSTRAINT: i64 = 2606;
pub(super) const PG_PROC: i64 = 1255;
pub(super) const PG_NAMESPACE: i64 = 2615;

/// The relation an object was made with or itself, its turn there, and a
/// number to tell equal ones apart.
pub(super) type Place = (i64, i64, i64);

/// Who depends on whom among the dropped objects.
#[derive(Default)]
pub(super) struct Links {
    /// Each object's dependents.
    pub(super) from: BTreeMap<Address, Vec<Address>>,
    /// The object another is a part of, and goes with.
    pub(super) whole: BTreeMap<Address, Address>,
    pub(super) normal: BTreeSet<Address>,
    pub(super) dependent: BTreeSet<Address>,
}

impl Links {
    fn add(&mut self, gone: &BTreeSet<Address>, object: Address, on: Address, kind: u8) {
        let held = |a: Address| {
            let whole = (a.0, a.1, 0);
            [a, whole].into_iter().find(|x| gone.contains(x))
        };
        let (Some(object), Some(on)) = (held(object), held(on)) else {
            return;
        };
        if object == on {
            return;
        }
        self.from.entry(on).or_default().push(object);
        self.dependent.insert(object);
        match kind {
            b'i' => {
                self.whole.insert(object, on);
            }
            b'n' => {
                self.normal.insert(object);
            }
            _ => {}
        }
    }

    /// `object` after everything that depends on it, its later dependents
    /// first: read backwards, the order PostgreSQL drops in.
    pub(super) fn visit(
        &self,
        object: Address,
        rank: &dyn Fn(Address) -> Place,
        seen: &mut BTreeSet<Address>,
        out: &mut Vec<Address>,
    ) {
        if seen.contains(&object) {
            return;
        }
        if let Some(whole) = self.whole.get(&object)
            && !seen.contains(whole)
        {
            return self.visit(*whole, rank, seen, out);
        }
        seen.insert(object);
        let mut dependents = self.from.get(&object).cloned().unwrap_or_default();
        dependents.sort_by_key(|d| core::cmp::Reverse(rank(*d)));
        for d in dependents {
            self.visit(d, rank, seen, out);
        }
        out.push(object);
    }
}

impl Engine {
    pub(super) fn links(&self, from: &Catalogs, gone: &BTreeSet<Address>) -> Links {
        let mut links = Links::default();
        let depend = Rows::new(sc::synth_pg_depend(self.active_catalog()));
        for row in &depend.rows {
            let at = |c: &str, o: &str, s: &str| {
                let sub = i32::try_from(depend.oid(row, s)).unwrap_or(0);
                (depend.oid(row, c), depend.oid(row, o), sub)
            };
            let kind = match depend.get(row, "deptype") {
                Some(Value::Char1(b)) => *b,
                _ => b'a',
            };
            links.add(
                gone,
                at("classid", "objid", "objsubid"),
                at("refclassid", "refobjid", "refobjsubid"),
                kind,
            );
        }
        // what pg_depend does not list: what belongs to a relation, a
        // domain, a publication or a schema, and what uses a type
        for (class, catalog, refs) in MORE_LINKS {
            let Some(rows) = from.rows(self, catalog) else {
                continue;
            };
            for row in &rows.rows {
                // a view's own rule is listed there
                if class == PG_REWRITE && sc::view_of_rule(rows.oid(row, "oid")).is_some() {
                    continue;
                }
                for (col, on, kind) in refs {
                    let me = (class, rows.oid(row, "oid"), 0);
                    links.add(gone, me, (*on, rows.oid(row, col), 0), *kind);
                }
            }
        }
        // a view goes because its query reads something, and so does its rule
        let views: Vec<Address> = (links.whole.iter())
            .filter(|(part, _)| part.0 == PG_REWRITE && links.normal.contains(part))
            .map(|(_, view)| *view)
            .collect();
        links.dependent.extend(&views);
        // the functions a multirange type is made with need it too
        let cat = self.active_catalog();
        let multirange = |(_, def): (_, &spg_storage::RangeTypeDef)| {
            let oid = cat.oid_of(OidClass::Type, &def.multirange)?;
            Some((PG_TYPE, i64::from(oid), 0))
        };
        let multiranges = cat.range_types().iter().filter_map(multirange);
        links
            .normal
            .extend(multiranges.filter(|m| gone.contains(m)));
        links.normal.extend(views);
        links
    }

    /// Where an object comes among what depends on another: in the order
    /// PostgreSQL makes them, a table's own parts right after it.
    pub(super) fn made_at(&self, from: &Catalogs, at: Address) -> Place {
        let cat = self.active_catalog();
        let own = (at.1, 0, 0);
        let row = |catalog: &'static str| {
            let rows = from.rows(self, catalog)?;
            let at = rows.rows.iter().position(|r| rows.oid(r, "oid") == at.1)?;
            Some((rows, at))
        };
        match at.0 {
            PG_REWRITE => match sc::view_of_rule(at.1) {
                Some(view) => (view, 2, 0),
                None => (i64::MAX, 0, at.1),
            },
            PG_POLICY => (i64::MAX, 0, at.1),
            PG_ATTRDEF => row("pg_attrdef").map_or(own, |(d, i)| {
                (d.oid(&d.rows[i], "adrelid"), 3, d.oid(&d.rows[i], "adnum"))
            }),
            PG_CONSTRAINT => row("pg_constraint").map_or(own, |(c, i)| {
                let row = &c.rows[i];
                let kind = match c.get(row, "contype") {
                    Some(Value::Char1(b)) => *b,
                    _ => b'c',
                };
                let place = match kind {
                    b'c' => (4, at.1),
                    b'n' => (5, at.1),
                    b'p' => (6, 0),
                    b'f' => (8, at.1),
                    _ => (7, c.oid(row, "conindid")),
                };
                match c.oid(row, "conrelid") {
                    // a domain's
                    0 => (i64::MAX, 0, at.1),
                    rel => (rel, place.0, place.1),
                }
            }),
            PG_TYPE => u32::try_from(at.1)
                .ok()
                .and_then(|oid| cat.object_for_oid(OidClass::RowType, oid))
                .and_then(|key| sc::relation_oid(cat, key))
                .map_or(own, |rel| (rel, 1, 0)),
            // a serial column's sequence is made ahead of its table, a
            // composite type's relation ahead of its array type
            PG_CLASS => match self.serial_table(at.1) {
                Some(table) => (table, 0, at.1),
                None if self.composite_relation(at.1) => (0, 0, 0),
                None => own,
            },
            _ => own,
        }
    }

    /// The table whose serial or identity column draws from sequence `oid`.
    fn serial_table(&self, oid: i64) -> Option<i64> {
        let cat = self.active_catalog();
        let oid = u32::try_from(oid).ok()?;
        if let Some(key) = cat.object_for_oid(OidClass::SerialSequence, oid) {
            return key.split_once('/')?.0.parse().ok();
        }
        let key = cat.object_for_oid(OidClass::Sequence, oid)?;
        let (table, column) = cat.sequences_all().get(key)?.owned_by.as_ref()?;
        let columns = &cat.get(table)?.schema().columns;
        let serial = |c: &spg_storage::ColumnSchema| c.name == *column && c.auto_increment;
        columns
            .iter()
            .any(serial)
            .then(|| sc::relation_oid(cat, table))?
    }

    fn composite_relation(&self, oid: i64) -> bool {
        let cat = self.active_catalog();
        sc::relation_key_for_oid(cat, oid).is_some_and(|k| cat.composite_types().contains_key(&k))
    }
}

/// A catalog column that names what its row depends on, the catalog that is
/// in, and how.
type Reference = (&'static str, i64, u8);

const MORE_LINKS: [(i64, &str, &[Reference]); 12] = [
    (PG_REWRITE, "pg_rewrite", &[("ev_class", PG_CLASS, b'n')]),
    (PG_POLICY, "pg_policy", &[("polrelid", PG_CLASS, b'a')]),
    (
        PG_CONSTRAINT,
        "pg_constraint",
        &[("contypid", PG_TYPE, b'a')],
    ),
    (
        6106,
        "pg_publication_rel",
        &[("prpubid", 6104, b'a'), ("prrelid", PG_CLASS, b'a')],
    ),
    (
        6237,
        "pg_publication_namespace",
        &[("pnpubid", 6104, b'a'), ("pnnspid", PG_NAMESPACE, b'a')],
    ),
    (
        2605,
        "pg_cast",
        &[
            ("castsource", PG_TYPE, b'n'),
            ("casttarget", PG_TYPE, b'n'),
            ("castfunc", PG_PROC, b'n'),
        ],
    ),
    (
        2617,
        "pg_operator",
        &[
            ("oprnamespace", PG_NAMESPACE, b'n'),
            ("oprleft", PG_TYPE, b'n'),
            ("oprright", PG_TYPE, b'n'),
            ("oprcode", PG_PROC, b'n'),
        ],
    ),
    (
        3456,
        "pg_collation",
        &[("collnamespace", PG_NAMESPACE, b'n')],
    ),
    (
        2607,
        "pg_conversion",
        &[("connamespace", PG_NAMESPACE, b'n')],
    ),
    (3600, "pg_ts_dict", &[("dictnamespace", PG_NAMESPACE, b'n')]),
    (
        3602,
        "pg_ts_config",
        &[("cfgnamespace", PG_NAMESPACE, b'n')],
    ),
    (
        826,
        "pg_default_acl",
        &[("defaclnamespace", PG_NAMESPACE, b'a')],
    ),
];
