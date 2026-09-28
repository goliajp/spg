//! The relation an oid names, and the oid a relation name reaches: the
//! one pair every `::regclass`, `pg_class` join and oid-taking function
//! goes through.

use super::*;

/// The OID of a sequence: one `CREATE SEQUENCE` made by its key, the one
/// a serial column implies by its table and column.
pub(crate) fn sequence_oid(cat: &Catalog, key: &str, def: &spg_storage::SequenceDef) -> i64 {
    let oid = if cat.sequences_all().contains_key(key) {
        cat.oid_of(spg_storage::OidClass::Sequence, key)
    } else {
        def.owned_by
            .as_ref()
            .and_then(|(table, column)| cat.serial_key(table, column))
            .and_then(|k| cat.oid_of(spg_storage::OidClass::SerialSequence, &k))
    };
    i64::from(oid.expect("every sequence is given an OID when it comes to exist"))
}

/// The OID of the table stored under `key`.
pub(crate) fn table_oid(cat: &Catalog, key: &str) -> i64 {
    i64::from(
        cat.oid_of(spg_storage::OidClass::Table, key)
            .expect("every table is given an OID when created"),
    )
}

/// The OID of the view stored under `key`.
pub(crate) fn view_oid(cat: &Catalog, key: &str) -> i64 {
    i64::from(
        cat.oid_of(spg_storage::OidClass::View, key)
            .expect("every view is given an OID when created"),
    )
}

/// 9.0.1 (C9) — the STORED KEY an oid names together with the name a
/// client reads for it. Every oid→name answer comes from this one walk,
/// so the name a tool is shown and the key the engine looks the
/// relation up by cannot drift apart.
fn relation_entry_for_oid(cat: &Catalog, oid: i64) -> Option<(String, String)> {
    let registered = u32::try_from(oid).ok().and_then(|o| {
        [spg_storage::OidClass::Table, spg_storage::OidClass::View]
            .into_iter()
            .find_map(|class| cat.object_for_oid(class, o))
    });
    if let Some(key) = registered {
        // 9.0.0 (C8) — a relation of ANOTHER database has an oid and is
        // not this session's to name, nor is another session's
        // temporary one.
        if !cat.in_current_database(key) {
            return None;
        }
        let listed = cat.listed_name(key)?;
        return Some((String::from(key), String::from(listed)));
    }
    for ci in catalog_indexes(cat) {
        if ci.oid == oid {
            let listed = alloc::string::String::from(cat.listed_name(&ci.name)?);
            return Some((index_key(&ci), listed));
        }
    }
    for (key, def) in crate::sequence::catalog_sequences(cat) {
        let Some(listed) = cat.listed_name(&key) else {
            continue;
        };
        if sequence_oid(cat, &key, &def) == oid {
            let listed = alloc::string::String::from(listed);
            return Some((key, listed));
        }
    }
    // 9.2.0 — a composite type's own `pg_class` row (relkind `c`).
    if let Ok(oid) = u32::try_from(oid)
        && let Some(key) = cat.object_for_oid(spg_storage::OidClass::CompositeRelation, oid)
    {
        let listed = alloc::string::String::from(cat.listed_name(key)?);
        return Some((alloc::string::String::from(key), listed));
    }
    None
}

/// 9.0.2 (C9) — the stored KEY an oid names. A caller that goes on to
/// LOOK THE RELATION UP wants this, not the readable name: two schemas can
/// hold one name, and searching again by it finds the first one.
pub(crate) fn relation_key_for_oid(cat: &Catalog, oid: i64) -> Option<String> {
    relation_entry_for_oid(cat, oid).map(|(key, _)| key)
}

pub(crate) fn relation_name_for_oid(cat: &Catalog, oid: i64) -> Option<String> {
    relation_entry_for_oid(cat, oid).map(|(_, listed)| listed)
}

/// 9.0.1 (C9) — the index a bare name reaches: the first schema on the
/// session's search path that holds an index called that. An empty path
/// means `public` alone, which is where a session that never set one
/// resolves.
fn index_key_on_path(cat: &Catalog, listed: &str) -> Option<String> {
    let indexes = catalog_indexes(cat);
    let named = |schema: &str| {
        indexes.iter().find(|ci| {
            cat.listed_name(&ci.name) == Some(listed)
                && spg_sql::namespace::schema_of(&ci.table) == schema
        })
    };
    let path = cat.effective_search_path();
    if path.is_empty() {
        return named(spg_sql::namespace::PUBLIC).map(index_key);
    }
    path.iter().find_map(|s| named(s)).map(index_key)
}

/// 9.0.3 — the sequence a bare name reaches, serial columns' own
/// included: the first schema on the search path that holds one of that
/// name. An empty path means `public` alone.
fn sequence_key_on_path(cat: &Catalog, listed: &str) -> Option<String> {
    let keys: alloc::vec::Vec<String> = crate::sequence::catalog_sequences(cat)
        .into_iter()
        .map(|(key, _)| key)
        .filter(|key| cat.listed_name(key) == Some(listed))
        .collect();
    let in_schema = |schema: &str| {
        keys.iter()
            .find(|key| spg_sql::namespace::schema_of(key) == schema)
            .cloned()
    };
    let path = cat.effective_search_path();
    if path.is_empty() {
        return in_schema(spg_sql::namespace::PUBLIC);
    }
    path.iter().find_map(|s| in_schema(s))
}

/// An index's key: it lives in its table's schema, as on PostgreSQL. Its
/// stored name carries no schema, so reading the schema off the name put
/// every index in `public` — `'sx.i'::regclass` found nothing and an index
/// of `sx` printed unqualified with `sx` off the search path.
fn index_key(ci: &CatalogIndex) -> String {
    spg_sql::namespace::qualified_key(
        spg_sql::namespace::schema_of(&ci.table),
        spg_sql::namespace::bare_of(&ci.name),
    )
}

/// The composite type a bare name reaches, as a relation.
fn composite_key_on_path(cat: &Catalog, listed: &str) -> Option<String> {
    let path = cat.effective_search_path();
    let public = [String::from(spg_sql::namespace::PUBLIC)];
    let path = if path.is_empty() {
        &public[..]
    } else {
        &path[..]
    };
    path.iter()
        .map(|s| spg_sql::namespace::qualified_key(s, listed))
        .find(|key| cat.composite_types().contains_key(key))
}

/// 9.0.1 (C9) — how PostgreSQL WRITES the relation an oid names: bare
/// when a client writing that bare name would reach this very relation,
/// qualified otherwise. Measured on 18.6 — `'q1.only_here'::regclass`
/// prints `q1.only_here` while `q1` is off the search path and
/// `only_here` once it is on it, and it stays qualified whenever
/// another schema on the path shadows the name.
///
/// `conrelid::regclass` printed a bare `t` for both `public.t` and
/// `sa.t`, so a schema diff read two different tables as one.
pub(crate) fn relation_display_for_oid(cat: &Catalog, oid: i64) -> Option<String> {
    let (key, listed) = relation_entry_for_oid(cat, oid)?;
    if reached_by_bare_name(cat, &key, &listed) {
        return Some(listed);
    }
    // The qualifier is written even when it is `public`: a relation in
    // `public` that another schema on the path SHADOWS can only be
    // named `public.tz`, and PostgreSQL 18.6 writes exactly that
    // (measured, with `q3` ahead of `public` and a `tz` in each).
    Some(alloc::format!(
        "{}.{listed}",
        spg_sql::namespace::schema_of(&key)
    ))
}

/// `pg_table_is_visible`: whether the relation an oid names is the one
/// its bare name reaches. `None` when the oid names no relation here.
pub(crate) fn relation_is_visible(cat: &Catalog, oid: i64) -> Option<bool> {
    let (key, listed) = relation_entry_for_oid(cat, oid)?;
    Some(reached_by_bare_name(cat, &key, &listed))
}

fn reached_by_bare_name(cat: &Catalog, key: &str, listed: &str) -> bool {
    let reached = cat
        .path_key(listed)
        // An INDEX is in no registry the catalog path-resolves, so its
        // own walk answers: the first schema on the path that holds an
        // index of this name.
        .or_else(|| index_key_on_path(cat, listed))
        // 9.0.3 — nor is a serial column's own sequence: printed
        // `public.st_id_seq` where PostgreSQL prints `st_id_seq`.
        .or_else(|| sequence_key_on_path(cat, listed))
        .or_else(|| composite_key_on_path(cat, listed));
    reached.as_deref() == Some(key)
}

pub(crate) fn relation_oid(cat: &Catalog, bare: &str) -> Option<i64> {
    relation_oid_by(cat, bare, RelationOidBy::Key)
        .or_else(|| relation_oid_by(cat, bare, RelationOidBy::ListedName))
}

/// 9.0.1 (C9) — which spelling `relation_oid` is matching on.
///
/// Callers hold one of two things. A catalog synth walks a registry and
/// hands over the STORED KEY (`sa\0s`); a user's `'s'::regclass` hands
/// over the name a client writes. Matching only the listed name gave a
/// sequence in a schema no oid at all — `pg_get_sequence_data` then
/// returned no row for a sequence `pg_class` and `pg_sequence` both
/// list, and `pg_dump` dereferenced the missing row and SEGFAULTED.
///
/// The key pass runs FIRST and completely, so `public.s` and `sa.s`
/// keep distinct oids: a bare `s` can only fall through to the listed
/// pass once no key is spelled that way.
#[derive(Clone, Copy, PartialEq, Eq)]
enum RelationOidBy {
    Key,
    ListedName,
}

fn relation_oid_by(cat: &Catalog, want: &str, by: RelationOidBy) -> Option<i64> {
    // 9.0.1 (C8+C9) — the name pass compares what a client READS, and
    // a relation of another database reads as its own bare name. The
    // key pass cannot confuse the two (a foreign key carries its
    // database), but the name pass would have answered `'c8t'::regclass`
    // from a database that does not hold it.
    let mine = |key: &str| by == RelationOidBy::Key || cat.in_current_database(key);
    // v7.39 (round 437) — the RAW list, because that is the order the synths
    // assign oids in (a foreign session's temporary table still consumes
    // its slot, it is only left out of the OUTPUT). The name is matched
    // through the session's temp namespace, so `tmp` finds the caller's own
    // temporary table at its real catalog position.
    let stored = cat.temp_name_for(want);
    for tname in cat.table_names() {
        let matched = mine(&tname)
            && match by {
                RelationOidBy::Key => tname == want || Some(&tname) == stored.as_ref(),
                RelationOidBy::ListedName => cat.listed_name(&tname) == Some(want),
            };
        if matched {
            return Some(table_oid(cat, &tname));
        }
    }
    for vkey in cat.views_all().keys() {
        let matched = mine(vkey)
            && match by {
                RelationOidBy::Key => vkey == want,
                RelationOidBy::ListedName => cat.listed_name(vkey) == Some(want),
            };
        if matched {
            return Some(view_oid(cat, vkey));
        }
    }
    for ci in catalog_indexes(cat) {
        let matched = mine(&ci.name)
            && match by {
                RelationOidBy::Key => index_key(&ci) == want,
                RelationOidBy::ListedName => cat.listed_name(&ci.name) == Some(want),
            };
        if matched {
            return Some(ci.oid);
        }
    }
    for (key, def) in crate::sequence::catalog_sequences(cat) {
        let Some(listed) = cat.listed_name(&key) else {
            continue;
        };
        let matched = mine(&key)
            && match by {
                RelationOidBy::Key => key == want,
                RelationOidBy::ListedName => listed == want,
            };
        if matched {
            return Some(sequence_oid(cat, &key, &def));
        }
    }
    // 9.2.0 — a composite type is a relation too: `'cz'::regclass` is its
    // `pg_class` row on PostgreSQL 18.6, where SPG answered `relation "cz"
    // does not exist`.
    let key = match by {
        RelationOidBy::Key => cat
            .composite_types()
            .contains_key(want)
            .then(|| String::from(want)),
        RelationOidBy::ListedName => composite_key_on_path(cat, want),
    }?;
    Some(super::user_types::composite_relation_oid(cat, &key))
}
