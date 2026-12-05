//! Which writes a subscription stream carries: those to tables the
//! requested publications cover and, for a subscription that knows its
//! tables, only to those.
//!
//! Tables are known by OID, which a rename or a move to another schema
//! keeps, as PostgreSQL keeps a subscription's tables: a write names its
//! table by key or spelling, and the filter looks the name up in the
//! catalog as it last read it. After a catalog change the decoder has it
//! read the catalog again when a write names a table it does not know.
//!
//! A partitioned table is published and subscribed by its leaves (or its
//! root), so a write matches by partition family: a write to a partition
//! is covered when a table above it is, and one through a partitioned
//! table reaches a subscriber of its partitions.

use std::collections::{BTreeMap, HashMap, HashSet};

use crate::ServerState;

/// The publisher's tables: catalog key, OID, and for a partition its
/// partitioned table's key (`Engine::catalog_tables`).
pub(crate) type CatalogTables = Vec<(String, u32, Option<String>)>;

/// The tables a subscription's publications cover, OR-combined: a write
/// is forwarded when any requested publication covers its table.
#[derive(Debug, Clone, Default)]
pub(crate) struct PublicationFilter {
    /// A publication of all tables was requested.
    any_all_tables: bool,
    /// The tables listed.
    allow: HashSet<u32>,
    /// The schemas listed: every table in them.
    schemas: HashSet<String>,
    /// Per publication of all tables but some, the tables it leaves out.
    deny_sets: Vec<HashSet<u32>>,
    /// The tables the subscriber receives, with the position their rows
    /// were copied at; `None` for one made before 9.2.0, which receives
    /// all its publications cover.
    subscribed: Option<HashMap<u32, u64>>,
    /// Where the subscriber's stream resumes.
    resume: u64,
    /// Every table by key and by spelling.
    oids: HashMap<String, u32>,
    /// Every table's key.
    keys: HashMap<u32, String>,
    /// Each partition's partitioned table.
    parents: HashMap<u32, u32>,
    /// The subscriber's tables and the partitioned tables above them.
    reach: HashSet<u32>,
    /// Whether any of its tables was copied past `resume`.
    any_late: bool,
}

impl PublicationFilter {
    /// Accept everything: a subscriber that requested no publication.
    fn accept_all() -> Self {
        Self {
            any_all_tables: true,
            ..Self::default()
        }
    }

    /// Take the catalog's tables as they are now.
    pub(crate) fn read_catalog(&mut self, tables: CatalogTables) {
        self.oids.clear();
        self.keys.clear();
        for (key, oid, _) in &tables {
            for k in key_and_spelling(key) {
                self.oids.insert(k, *oid);
            }
            self.keys.insert(*oid, key.clone());
        }
        self.parents = (tables.into_iter())
            .filter_map(|(_, oid, parent)| Some((oid, *self.oids.get(&parent?)?)))
            .collect();
        self.reach();
    }

    fn reach(&mut self) {
        let subscribed = self.subscribed.iter().flat_map(HashMap::keys);
        self.reach = subscribed.flat_map(|o| self.lineage(*o)).collect();
    }

    /// Whether `owner` names a table the filter knows.
    pub(crate) fn knows(&self, owner: &str) -> bool {
        self.oids.contains_key(owner)
    }

    /// The subscriber receives `tables` (OID, in decimal → where its rows
    /// were copied) and resumes at `resume`.
    pub(super) fn subscribe(&mut self, tables: &BTreeMap<String, u64>, resume: u64) {
        let parsed = tables
            .iter()
            .filter_map(|(k, at)| Some((k.parse().ok()?, *at)));
        self.subscribed = Some(parsed.collect());
        self.resume = resume;
        self.any_late = tables.values().any(|at| *at > resume);
        self.reach();
    }

    /// `oid` and the partitioned tables above it, nearest first.
    fn lineage(&self, oid: u32) -> Vec<u32> {
        let mut out = vec![oid];
        while let Some(parent) = out.last().and_then(|o| self.parents.get(o)) {
            out.push(*parent);
        }
        out
    }

    pub(crate) fn accepts_owner(&self, owner: &str) -> bool {
        let Some(&oid) = self.oids.get(owner) else {
            // a table made since the catalog was read: no subscriber has
            // it yet, and only a publication by schema or of all tables
            // can cover it
            return self.subscribed.is_none()
                && (self.any_all_tables
                    || self.schemas.contains(schema_of(owner))
                    || !self.deny_sets.is_empty());
        };
        let lineage = self.lineage(oid);
        (self.subscribed.is_none() || lineage.iter().any(|o| self.reach.contains(o)))
            && self.publishes(&lineage)
    }

    /// Where the subscriber copied `owner`'s rows, when that is past where
    /// its stream resumed: a transaction that committed there or before is
    /// in the copy. A write through a partitioned table goes by the latest
    /// copy of a partition below it.
    pub(crate) fn late_at(&self, owner: &str) -> Option<u64> {
        let subscribed = self.subscribed.as_ref()?;
        let late = |o: &u32| subscribed.get(o).copied().filter(|at| *at > self.resume);
        if !self.any_late {
            return None;
        }
        let oid = *self.oids.get(owner)?;
        let below = (subscribed.keys())
            .filter(|o| **o != oid && self.lineage(**o).contains(&oid))
            .filter_map(late)
            .max();
        below.or_else(|| self.lineage(oid).iter().find_map(late))
    }

    /// Whether a write to the first table of `lineage` is published.
    fn publishes(&self, lineage: &[u32]) -> bool {
        if self.any_all_tables || lineage.iter().any(|o| self.allow.contains(o)) {
            return true;
        }
        let in_schema =
            |o: &u32| (self.keys.get(o)).is_some_and(|k| self.schemas.contains(schema_of(k)));
        lineage.iter().any(in_schema)
            || (self.deny_sets.iter()).any(|deny| lineage.iter().all(|o| !deny.contains(o)))
    }
}

/// The schema of a catalog key or a spelling.
fn schema_of(key: &str) -> &str {
    key.split_once(['\0', '.']).map_or("public", |(s, _)| s)
}

/// The publisher's tables as its catalog has them now; `None` when the
/// engine cannot be read.
pub(crate) fn catalog_tables(state: &ServerState) -> Option<CatalogTables> {
    Some(crate::handles::read(state).ok()?.catalog_tables())
}

/// The filter for the publications a subscriber requested; one this server
/// does not have contributes nothing. A row filter, a column list or a
/// `publish` that leaves out a kind of change is refused: a record carries
/// the statement, which cannot be cut down to the rows or columns covered.
pub(super) fn build_publication_filter(
    state: &ServerState,
    names: &[String],
) -> Result<PublicationFilter, String> {
    let eng = match crate::handles::read(state) {
        Ok(e) => e,
        Err(_) => return Ok(PublicationFilter::accept_all()),
    };
    let mut filter = PublicationFilter {
        any_all_tables: names.is_empty(),
        ..PublicationFilter::default()
    };
    filter.read_catalog(eng.catalog_tables());
    for n in names {
        let Some(p) = eng.publication(n) else {
            eprintln!(
                "spg-server: subscriber requested unknown publication {n:?} — \
                 contributes no records"
            );
            continue;
        };
        if p.tables
            .iter()
            .any(|t| t.filter.is_some() || t.columns.is_some())
        {
            return Err(format!(
                "publication \"{n}\" has a row filter or a column list, which this server's \
                 replication cannot apply"
            ));
        }
        if p.publish != spg_storage::PublishedActions::ALL {
            return Err(format!(
                "publication \"{n}\" leaves out some kinds of change, which this server's \
                 replication cannot apply"
            ));
        }
        let oids = |keys: &mut dyn Iterator<Item = &String>| {
            keys.filter_map(|k| filter.oids.get(k).copied())
                .collect::<HashSet<_>>()
        };
        match (p.all_tables, p.except.is_empty()) {
            (true, true) => filter.any_all_tables = true,
            (true, false) => {
                let deny = oids(&mut p.except.iter());
                filter.deny_sets.push(deny);
            }
            (false, _) => {
                let allow = oids(&mut p.tables.iter().map(|t| &t.table));
                filter.allow.extend(allow);
                filter.schemas.extend(p.schemas.iter().cloned());
            }
        }
    }
    Ok(filter)
}

/// A catalog key (`schema\0table`, or a bare `public` name) and how a
/// statement spells it.
fn key_and_spelling(key: &str) -> [String; 2] {
    [key.to_string(), key.replace('\0', ".")]
}

#[cfg(test)]
mod tests;
