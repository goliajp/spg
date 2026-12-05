//! Which writes a subscription stream carries: those to tables the
//! requested publications cover and, for a subscription that knows its
//! tables, only to those.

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
        self.late.clear();
        for (key, &at) in tables {
            for k in key_and_spelling(key) {
                if at > resume {
                    self.late.insert(k.clone(), at);
                }
                subscribed.insert(k);
            }
        }
        self.subscribed = Some(subscribed);
    }

    pub(crate) fn accepts_owner(&self, owner: &str) -> bool {
        self.subscribed.as_ref().is_none_or(|s| s.contains(owner)) && self.publishes(owner)
    }

    /// Where the subscriber copied `owner`'s rows, when that is past where
    /// its stream resumed: a transaction that committed there or before is
    /// in the copy.
    pub(crate) fn late_at(&self, owner: &str) -> Option<u64> {
        self.late.get(owner).copied()
    }

    fn publishes(&self, owner: &str) -> bool {
        if self.any_all_tables || self.allow.contains(owner) {
            return true;
        }
        let schema = match owner.split_once(['\0', '.']) {
            Some((s, _)) => s,
            None => "public",
        };
        self.schemas.contains(schema) || self.deny_sets.iter().any(|deny| !deny.contains(owner))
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
    if names.is_empty() {
        return Ok(PublicationFilter::accept_all());
    }
    let eng = match crate::handles::read(state) {
        Ok(e) => e,
        Err(_) => return Ok(PublicationFilter::accept_all()),
    };
    let mut filter = PublicationFilter::none();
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
}
