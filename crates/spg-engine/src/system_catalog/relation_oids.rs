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
/// session's search path that holds an index called that.
fn index_key_on_path(cat: &Catalog, listed: &str) -> Option<String> {
    let indexes = catalog_indexes(cat);
    let named = |schema: &str| {
        indexes.iter().find(|ci| {
            cat.listed_name(&ci.name) == Some(listed)
                && spg_sql::namespace::schema_of(&ci.table) == schema
        })
    };
    cat.effective_search_path()
        .iter()
        .find_map(|s| named(s))
        .map(index_key)
}

/// An index of this bare name exists, but not in a schema on the path.
pub(crate) fn index_off_path(cat: &Catalog, listed: &str) -> bool {
    index_key_on_path(cat, listed).is_none()
        && catalog_indexes(cat)
            .iter()
            .any(|ci| cat.listed_name(&ci.name) == Some(listed))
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
    cat.effective_search_path()
        .iter()
        .find_map(|s| in_schema(s))
}

/// An index's key: it lives in its table's database and schema, as on PostgreSQL. Its
/// stored name carries no schema, so reading the schema off the name put
/// every index in `public` — `'sx.i'::regclass` found nothing and an index
/// of `sx` printed unqualified with `sx` off the search path.
fn index_key(ci: &CatalogIndex) -> String {
    spg_sql::namespace::sibling_key(&ci.table, spg_sql::namespace::bare_of(&ci.name))
}

/// The composite type a bare name reaches, as a relation.
fn composite_key_on_path(cat: &Catalog, listed: &str) -> Option<String> {
    let path = cat.effective_search_path();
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
    let q = crate::eval::strings::pg_quote_ident;
    if reached_by_bare_name(cat, &key, &listed) {
        return Some(q(&listed));
    }
    // qualified even by `public`, when another schema on the path shadows
    // the name (measured); each part quoted as an identifier needs
    Some(alloc::format!(
        "{}.{}",
        q(spg_sql::namespace::schema_of(&key)),
        q(&listed)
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

/// The oid of the relation stored under `key`, which a created database's
/// keys hold.
pub(crate) fn relation_oid(cat: &Catalog, key: &str) -> Option<i64> {
    relation_oid_by_key(cat, &cat.in_this_database(key))
}

/// The oid of the relation a bare name a client wrote reaches: the
/// session's temporary one, else the first schema on the search path
/// holding the name, whatever its kind. A relation in a schema off the
/// path is not reached (`relation "w" does not exist` on PostgreSQL).
pub(crate) fn relation_oid_on_path(cat: &Catalog, name: &str) -> Option<i64> {
    if let Some(mangled) = cat.temp_name_for(name)
        && let Some(oid) = relation_oid_by_key(cat, &mangled)
    {
        return Some(oid);
    }
    let path = cat.effective_search_path();
    path.iter().find_map(|s| {
        let key = spg_sql::namespace::qualified_key(s, name);
        relation_oid_by_key(cat, &cat.in_this_database(&key))
    })
}

fn relation_oid_by_key(cat: &Catalog, want: &str) -> Option<i64> {
    let stored = cat.temp_name_for(want);
    for tname in cat.table_names() {
        if tname == want || Some(&tname) == stored.as_ref() {
            return Some(table_oid(cat, &tname));
        }
    }
    for vkey in cat.views_all().keys() {
        if vkey == want {
            return Some(view_oid(cat, vkey));
        }
    }
    for ci in catalog_indexes(cat) {
        if index_key(&ci) == want {
            return Some(ci.oid);
        }
    }
    for (key, def) in crate::sequence::catalog_sequences(cat) {
        if key == want && cat.listed_name(&key).is_some() {
            return Some(sequence_oid(cat, &key, &def));
        }
    }
    // 9.2.0 — a composite type is a relation too: `'cz'::regclass` is its
    // `pg_class` row on PostgreSQL 18.6, where SPG answered `relation "cz"
    // does not exist`.
    cat.composite_types()
        .contains_key(want)
        .then(|| super::user_types::composite_relation_oid(cat, want))
}

/// Is there an index keyed `key`?
pub(crate) fn index_exists(cat: &Catalog, key: &str) -> bool {
    catalog_indexes(cat).iter().any(|ci| index_key(ci) == key)
}

/// The sequences a listing of this database shows: another database's
/// are numbered and found by key, but not listed here.
pub(crate) fn sequences_here(
    cat: &Catalog,
) -> alloc::vec::Vec<(String, alloc::borrow::Cow<'_, spg_storage::SequenceDef>)> {
    let mut all = crate::sequence::catalog_sequences(cat);
    all.retain(|(k, _)| cat.in_current_database(k));
    all
}
