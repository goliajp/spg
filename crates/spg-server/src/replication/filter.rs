//! Which writes a subscription stream carries: those to tables the
//! requested publications cover and, for a subscription that knows its
//! tables, only to those. A write names the table it was made to, and a
//! partitioned table is published and subscribed by its leaves (or its
//! root), so a write matches by partition family: a write to a partition
//! is covered when a table above it is, and one through a partitioned
//! table reaches a subscriber of its partitions.

use std::collections::{BTreeMap, HashMap, HashSet};

use crate::ServerState;

/// The tables a subscription's publications cover, OR-combined: a write
/// is forwarded when any requested publication covers its table.
#[derive(Debug, Clone)]
pub(crate) struct PublicationFilter {
    /// A publication of all tables was requested.
    any_all_tables: bool,
    /// The tables listed, by key and by spelling.
    allow: HashSet<String>,
    /// The schemas listed: every table in them.
    schemas: HashSet<String>,
    /// Per publication of all tables but some, the tables it leaves out.
    deny_sets: Vec<HashSet<String>>,
    /// The tables the subscriber receives, by key and by spelling; `None`
    /// for one made before 9.2.0, which receives all its publications cover.
    subscribed: Option<HashSet<String>>,
    /// Its tables whose rows it copied past where its stream resumes, by
    /// key and by spelling, with the position of the copy.
    late: HashMap<String, u64>,
    /// The same for the partitioned tables above such a table.
    late_below: HashMap<String, u64>,
    /// Each partition's partitioned table, by key and by spelling.
    parents: HashMap<String, String>,
}

impl PublicationFilter {
    /// Accept nothing yet.
    fn none() -> Self {
        Self {
            any_all_tables: false,
            allow: HashSet::new(),
            schemas: HashSet::new(),
            deny_sets: Vec::new(),
            subscribed: None,
            late: HashMap::new(),
            late_below: HashMap::new(),
            parents: HashMap::new(),
        }
    }

    /// Accept everything: a subscriber that requested no publication.
    fn accept_all() -> Self {
        Self {
            any_all_tables: true,
            ..Self::none()
        }
    }

    /// The subscriber receives `tables` (catalog key → where its rows were
    /// copied) and resumes at `resume`.
    pub(super) fn subscribe(&mut self, tables: &BTreeMap<String, u64>, resume: u64) {
        let mut subscribed = HashSet::new();
        let (mut late, mut late_below) = (HashMap::new(), HashMap::new());
        for (key, &at) in tables {
            for (i, table) in self.lineage(key).into_iter().enumerate() {
                for k in key_and_spelling(table) {
                    if at > resume {
                        let into = if i == 0 { &mut late } else { &mut late_below };
                        let was = into.entry(k.clone()).or_insert(at);
                        *was = (*was).max(at);
                    }
                    subscribed.insert(k);
                }
            }
        }
        (self.late, self.late_below) = (late, late_below);
        self.subscribed = Some(subscribed);
    }

    /// `owner` and the partitioned tables above it, nearest first.
    fn lineage<'a>(&'a self, owner: &'a str) -> Vec<&'a str> {
        let mut out = vec![owner];
        while let Some(parent) = out.last().and_then(|k| self.parents.get(*k)) {
            out.push(parent);
        }
        out
    }

    pub(crate) fn accepts_owner(&self, owner: &str) -> bool {
        let lineage = self.lineage(owner);
        self.subscribed
            .as_ref()
            .is_none_or(|s| lineage.iter().any(|k| s.contains(*k)))
            && self.publishes(&lineage)
    }

    /// Where the subscriber copied `owner`'s rows, when that is past where
    /// its stream resumed: a transaction that committed there or before is
    /// in the copy.
    pub(crate) fn late_at(&self, owner: &str) -> Option<u64> {
        self.late_below.get(owner).copied().or_else(|| {
            let lineage = self.lineage(owner);
            lineage.iter().find_map(|k| self.late.get(*k).copied())
        })
    }

    /// Whether a write to the first table of `lineage` is published.
    fn publishes(&self, lineage: &[&str]) -> bool {
        if self.any_all_tables || lineage.iter().any(|k| self.allow.contains(*k)) {
            return true;
        }
        let schema = |k: &str| match k.split_once(['\0', '.']) {
            Some((s, _)) => s.to_string(),
            None => "public".to_string(),
        };
        lineage.iter().any(|k| self.schemas.contains(&schema(k)))
            || (self.deny_sets.iter()).any(|deny| lineage.iter().all(|k| !deny.contains(*k)))
    }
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
    let parents = (eng.partition_parents().into_iter())
        .flat_map(|(child, parent)| key_and_spelling(&child).map(|c| (c, parent.clone())))
        .collect();
    if names.is_empty() {
        return Ok(PublicationFilter {
            parents,
            ..PublicationFilter::accept_all()
        });
    }
    let mut filter = PublicationFilter {
        parents,
        ..PublicationFilter::none()
    };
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
        // a table by its catalog key, which a write's `TARGET` record
        // names, and by the key's spelling for a record without one
        let keys = |ts: &mut dyn Iterator<Item = &String>| {
            ts.flat_map(|t| key_and_spelling(t)).collect::<Vec<_>>()
        };
        match (p.all_tables, p.except.is_empty()) {
            (true, true) => filter.any_all_tables = true,
            (true, false) => filter
                .deny_sets
                .push(keys(&mut p.except.iter()).into_iter().collect()),
            (false, _) => {
                filter
                    .allow
                    .extend(keys(&mut p.tables.iter().map(|t| &t.table)));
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
mod tests {
    use super::*;

    #[test]
    fn publication_filter_accept_all_matches_everything() {
        let f = PublicationFilter::accept_all();
        assert!(f.accepts_owner("t1"));
        assert!(f.accepts_owner("anything"));
    }

    #[test]
    fn publication_filter_for_tables_allow_list() {
        let mut f = PublicationFilter::none();
        f.allow.insert("t1".to_string());
        f.allow.insert("t3".to_string());
        assert!(f.accepts_owner("t1"));
        assert!(!f.accepts_owner("t2"));
        assert!(f.accepts_owner("t3"));
        f.schemas.insert("sa".to_string());
        assert!(f.accepts_owner("sa\0t9") && f.accepts_owner("sa.t9"));
        assert!(!f.accepts_owner("sb.t9"));
    }

    #[test]
    fn publication_filter_all_tables_except_deny_list() {
        let mut deny = HashSet::new();
        deny.insert("bad".to_string());
        let f = PublicationFilter {
            deny_sets: vec![deny],
            ..PublicationFilter::none()
        };
        assert!(!f.accepts_owner("bad"));
        assert!(f.accepts_owner("good"));
    }

    #[test]
    fn publication_filter_or_combines_multiple_scopes() {
        // A subscription requesting two publications:
        // - FOR TABLE t1
        // - FOR ALL TABLES EXCEPT bad
        // OR-combine: accept if either accepts.
        let mut allow = HashSet::new();
        allow.insert("t1".to_string());
        let mut deny = HashSet::new();
        deny.insert("bad".to_string());
        let f = PublicationFilter {
            allow,
            deny_sets: vec![deny],
            ..PublicationFilter::none()
        };
        assert!(f.accepts_owner("t1")); // matched by ForTables
        assert!(f.accepts_owner("anything_else")); // accepted by AllTablesExcept (not in deny)
        assert!(!f.accepts_owner("bad")); // denied by AllTablesExcept AND not allowed by ForTables
    }

    #[test]
    fn subscribed_tables_narrow_the_publications_and_late_ones_are_named() {
        let mut f = PublicationFilter::accept_all();
        let tables = BTreeMap::from([("t".to_string(), 0), ("sa\0u".to_string(), 90)]);
        f.subscribe(&tables, 50);
        assert!(f.accepts_owner("t") && f.accepts_owner("sa\0u") && f.accepts_owner("sa.u"));
        assert!(
            !f.accepts_owner("v"),
            "a published table the subscriber lacks"
        );
        assert_eq!(f.late_at("t"), None);
        assert_eq!(f.late_at("sa.u"), Some(90));
        f.subscribe(&tables, 90);
        assert_eq!(
            f.late_at("sa\0u"),
            None,
            "copied at the position it resumes from"
        );
    }

    #[test]
    fn a_partition_family_matches_writes_through_the_parent_and_to_a_leaf() {
        let parents = HashMap::from([
            ("m1".to_string(), "m".to_string()),
            ("m2".to_string(), "m".to_string()),
        ]);
        let mut allow = HashSet::new();
        allow.insert("m".to_string());
        let mut f = PublicationFilter {
            allow,
            parents,
            ..PublicationFilter::none()
        };
        assert!(f.accepts_owner("m2"), "a partition of a published table");
        // subscribed by its leaves, one of them copied late
        f.subscribe(&BTreeMap::from([("m1".into(), 90), ("m2".into(), 0)]), 50);
        assert!(f.accepts_owner("m") && f.accepts_owner("m1") && f.accepts_owner("m2"));
        assert_eq!(f.late_at("m1"), Some(90));
        assert_eq!(f.late_at("m2"), None, "its sibling's copy is not its own");
        assert_eq!(f.late_at("m"), Some(90));
        // subscribed through the root
        f.subscribe(&BTreeMap::from([("m".into(), 90)]), 50);
        assert!(f.accepts_owner("m1"));
        assert_eq!(f.late_at("m1"), Some(90));
        assert!(!f.accepts_owner("t"));
    }
}
