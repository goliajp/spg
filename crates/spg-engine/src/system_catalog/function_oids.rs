//! The OIDs `pg_proc` gives user functions, the renumbering an upgraded
//! database gets, and keeping index OIDs in step with the indexes.

use super::*;

/// The OID of the function stored under signature `key`.
pub(crate) fn function_oid_of_key(cat: &Catalog, key: &str) -> i64 {
    i64::from(
        cat.oid_of(spg_storage::OidClass::Function, key)
            .expect("every function is given an OID when created"),
    )
}

/// Resolve a function NAME to the oid `pg_proc` gives it. `None` when no
/// function has that name, or when the name is overloaded — an overload
/// needs a signature (`regprocedure`), which is PG's rule too.
pub(crate) fn function_oid(cat: &Catalog, bare: &str) -> Option<i64> {
    let mut named = cat.functions().iter().filter(|(_, def)| def.name == bare);
    let (key, _) = named.next()?;
    if named.next().is_some() {
        return None;
    }
    Some(function_oid_of_key(cat, key))
}

/// The oid of one specific overload, matched by its canonical argument
/// types (`integer,text`).
pub(crate) fn function_oid_by_signature(cat: &Catalog, bare: &str, arg_types: &str) -> Option<i64> {
    cat.functions()
        .iter()
        .find(|(_, def)| def.name == bare && canonical_arg_types(&def.args_repr) == arg_types)
        .map(|(key, _)| function_oid_of_key(cat, key))
}

/// The user function behind a `pg_proc` oid.
pub(crate) fn user_function_for_oid(cat: &Catalog, oid: i64) -> Option<&spg_storage::FunctionDef> {
    let key = cat.object_for_oid(spg_storage::OidClass::Function, u32::try_from(oid).ok()?)?;
    cat.function_by_key(key)
}

/// The oids of the types a user function declares, as `proargtypes` lists
/// them; 0 for a type this catalog does not hold.
pub(crate) fn declared_arg_oids(cat: &Catalog, args_repr: &str) -> alloc::vec::Vec<u32> {
    let canonical = super::canonical_arg_types(args_repr);
    if canonical.is_empty() {
        return alloc::vec::Vec::new();
    }
    canonical
        .split(',')
        .map(|t| {
            crate::conversions::regtype_name_to_oid(t)
                .or_else(|| {
                    let (key, array) = crate::user_type_arrays::resolve_type_name(cat, t)?;
                    Some(crate::user_type_arrays::type_identity(cat, &key, array)?.0)
                })
                .and_then(|o| u32::try_from(o).ok())
                .unwrap_or(0)
        })
        .collect()
}

/// `pg_proc.prorettype`: a procedure returns void, `SETOF t` is t, and
/// `TABLE (…)` is record.
pub(crate) fn declared_return_oid(cat: &Catalog, returns: &str) -> i64 {
    let r = returns.trim();
    if crate::procedure::PROCEDURE == r {
        return 2278;
    }
    let r = r.strip_prefix("SETOF ").unwrap_or(r).trim();
    if r.get(..5).is_some_and(|w| w.eq_ignore_ascii_case("table")) {
        return 2249;
    }
    let oids = declared_arg_oids(cat, &alloc::format!("(r {r})"));
    oids.first().map_or(0, |o| i64::from(*o))
}

/// Bring a catalog read from an image up to what this binary reports: the
/// index OIDs an image from before 108 numbered the way its binary did (the
/// engine is what knows that rule), and the size estimates of indexes an
/// image kept none for.
pub(crate) fn complete_loaded_catalog(catalog: &mut spg_storage::Catalog) {
    if catalog.has_legacy_numbers() {
        let numbered = number_legacy_indexes(catalog);
        catalog.set_legacy_numbers(numbered);
    }
    crate::rel_estimates::measure_unmeasured_indexes(catalog);
}

impl crate::Engine {
    /// After recovering a database written before OIDs were kept: number
    /// its objects as the binary that wrote it would now report them.
    /// `true` when it did; the caller writes a snapshot so they stay.
    pub fn renumber_legacy_oids(&mut self) -> bool {
        self.renumber_legacy_oids_if(true)
    }

    /// The same, for a catalog a host recovered from a log alone:
    /// `numbered` says whether that log was started by a release that
    /// numbers from the counter; one an older release wrote is numbered by
    /// its rule.
    /// User types from before array types were numbered get theirs too.
    pub fn renumber_legacy_oids_if(&mut self, numbered: bool) -> bool {
        let renumbered = self.renumber_legacy_numbers(numbered);
        self.active_catalog_mut().number_missing_array_types() || renumbered
    }

    fn renumber_legacy_numbers(&mut self, numbered: bool) -> bool {
        if !numbered {
            self.active_catalog_mut().mark_legacy_numbered();
        }
        let before = self.active_catalog().oid_numbers();
        if !self.active_catalog_mut().renumber_legacy() {
            return false;
        }
        let indexes = number_legacy_indexes(self.active_catalog());
        let cat = self.active_catalog_mut();
        cat.set_legacy_numbers(indexes);
        // comments recovery made on the old numbers, then the image's own
        cat.renumber_comments(&before);
        crate::comment_on::adopt_legacy(cat);
        true
    }

    /// Give every index-shaped object an OID and forget those gone: run
    /// after each statement that can add, drop or rename one, since they
    /// come to exist in many places below the catalog.
    pub(crate) fn sync_index_oids(&mut self) {
        let wanted = index_identities(self.active_catalog());
        self.active_catalog_mut().sync_oids(
            &[
                spg_storage::OidClass::Index,
                spg_storage::OidClass::ConstraintIndex,
                spg_storage::OidClass::IndexDecl,
            ],
            &wanted,
        );
        self.sync_index_estimates();
    }
}
