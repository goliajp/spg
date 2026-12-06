//! The numbers an image from before FILE_VERSION 108 gave its objects.

use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;

use crate::{Catalog, NEW_OID_FLOOR, OidClass};

impl Catalog {
    /// Number the objects `keys` names anew, each in turn, as PostgreSQL
    /// numbers the indexes and constraints it rebuilds. References to the
    /// rebuilt indexes and constraints follow their new numbers.
    pub fn renew_oids(&mut self, keys: &[(OidClass, String)]) {
        let before: BTreeMap<(OidClass, String), u32> = (keys.iter())
            .filter_map(|(c, k)| Some(((*c, k.clone()), self.oid_of(*c, k)?)))
            .collect();
        for (class, key) in before.keys() {
            self.oids.make_mut().remove(&(*class, key.clone()));
        }
        let mut remapped = BTreeMap::new();
        for (class, key) in keys.iter().filter(|k| before.contains_key(k)) {
            let oid = self.assign_oid(*class, key);
            remapped.insert(before[&(*class, key.clone())], oid);
        }
        self.remap_cluster_index_oids(&before, &remapped);
        self.renumber_comments(&before);
    }

    /// Every key numbered in `class`.
    #[must_use]
    pub fn oid_keys(&self, class: OidClass) -> Vec<String> {
        (self.oids.keys())
            .filter(|(c, _)| *c == class)
            .map(|(_, k)| k.clone())
            .collect()
    }

    /// Number the objects of an image from before 108 the way that image's binary did, each
    /// class in key order from its own base (enums 50,001, functions 400,001, tables 16,384 in
    /// stored order, …); recovery replays that binary's WAL on top ([`Self::renumber_legacy`]).
    pub(crate) fn number_legacy(&mut self) {
        fn from<'a>(
            oids: &mut BTreeMap<(OidClass, String), u32>,
            class: OidClass,
            base: u32,
            keys: impl Iterator<Item = &'a String>,
        ) {
            for (oid, key) in (base..).zip(keys) {
                oids.insert((class, key.clone()), oid);
            }
        }
        let mut oids = BTreeMap::new();
        from(&mut oids, OidClass::Type, 50_001, self.enum_types.keys());
        from(
            &mut oids,
            OidClass::Type,
            54_001,
            self.composite_types.keys(),
        );
        from(
            &mut oids,
            OidClass::CompositeRelation,
            56_001,
            self.composite_types.keys(),
        );
        from(&mut oids, OidClass::Type, 58_001, self.domain_types.keys());
        let labels: Vec<String> = self
            .enum_types
            .iter()
            .flat_map(|(key, def)| {
                let type_oid = oids[&(OidClass::Type, key.clone())];
                def.labels
                    .iter()
                    .map(move |l| alloc::format!("{type_oid}/{l}"))
            })
            .collect();
        from(&mut oids, OidClass::EnumLabel, 60_001, labels.iter());
        from(
            &mut oids,
            OidClass::Function,
            400_001,
            self.functions_in_v110_order().iter(),
        );
        from(&mut oids, OidClass::Schema, 700_000, self.schemas.iter());
        from(
            &mut oids,
            OidClass::Extension,
            700_000,
            self.extensions.keys(),
        );
        let tables: Vec<String> = self.tables.iter().map(|t| t.schema.name.clone()).collect();
        from(&mut oids, OidClass::Table, 16_384, tables.iter());
        from(&mut oids, OidClass::View, 32_768, self.views.keys());
        // Sequences from 300,001: the ones CREATE SEQUENCE made in key
        // order, then those serial columns imply, table by table.
        let explicit = self.sequences.len();
        from(
            &mut oids,
            OidClass::Sequence,
            300_001,
            self.sequences.keys(),
        );
        let mut serials: Vec<String> = Vec::new();
        for t in &self.tables {
            let table = &t.schema.name;
            let table_oid = oids[&(OidClass::Table, table.clone())];
            for c in &t.schema.columns {
                let implied = alloc::format!("{table}_{}_seq", c.name);
                if c.auto_increment
                    && c.default_text.is_none()
                    && !self.sequences.contains_key(&implied)
                {
                    serials.push(alloc::format!("{table_oid}/{}", c.name));
                }
            }
        }
        let after = 300_001 + u32::try_from(explicit).expect("≤ 4G sequences");
        from(&mut oids, OidClass::SerialSequence, after, serials.iter());
        *self.oids.make_mut() = oids.into();
        self.next_oid = self.next_oid.max(NEW_OID_FLOOR);
        self.legacy_oids = true;
    }

    /// After recovering an image from before 108 and the WAL its binary wrote: number every object
    /// as that binary would now report it, so the upgrade moves nothing. `true` when it did — the
    /// caller then writes a snapshot, so the numbers are this image's from here on.
    pub fn renumber_legacy(&mut self) -> bool {
        if !self.legacy_oids {
            return false;
        }
        self.number_legacy();
        self.legacy_oids = false;
        true
    }
}
