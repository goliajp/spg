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

/// The oid `pg_proc` gives a function's name; `None` when no function, or
/// more than one, has it: an overload needs a signature (`regprocedure`).
pub(crate) fn function_oid(cat: &Catalog, bare: &str) -> Option<i64> {
    let mut named = cat.functions().iter().filter(|(_, def)| def.name == bare);
    let (key, _) = named.next()?;
    if named.next().is_some() {
        return None;
    }
    Some(function_oid_of_key(cat, key))
}

/// The oid of the function a trigger runs, by the name the trigger keeps;
/// 0 when it is not there.
pub(crate) fn trigger_function_oid(cat: &Catalog, name: &str) -> i64 {
    cat.trigger_function(name)
        .map_or(0, |(key, _)| function_oid_of_key(cat, key))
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
                    let (key, array) = crate::user_type_arrays::resolve_stored_type(cat, t)?;
                    Some(crate::user_type_arrays::type_identity(cat, &key, array)?.0)
                })
                // a bare row type is public's, as the signature keeps it
                .or_else(|| {
                    cat.row_type_oid(&super::proc_args::stored_relation(cat, t)?)
                        .map(i64::from)
                })
                .or_else(|| super::extension_procs::oid_by_name(cat, t))
                .and_then(|o| u32::try_from(o).ok())
                .unwrap_or(0)
        })
        .collect()
}

/// `pg_proc.prorettype`: a procedure returns void, `SETOF t` is t, and `TABLE (…)` is record.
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
    indexes::sync_catalog_index_oids(catalog);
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
    /// User types from before array types were numbered get theirs too,
    /// relations from before row types were their row types', and an
    /// installed extension's types from before they were numbered.
    pub fn renumber_legacy_oids_if(&mut self, numbered: bool) -> bool {
        let renumbered = self.renumber_legacy_numbers(numbered);
        let cat = self.active_catalog_mut();
        let ext_types: alloc::vec::Vec<String> = (cat.extensions().iter())
            .flat_map(|(e, s)| super::extension_types::type_keys(e, s))
            .collect();
        let ext_numbered = cat.number_types(&ext_types);
        let arrays = cat.number_missing_array_types();
        let row_types = cat.number_missing_row_types();
        let before = self.active_catalog().oid_numbers();
        self.sync_member_oids();
        let triggers = self.active_catalog().oid_numbers() != before;
        // and an older release's matrix columns become plain array columns
        let matrices = crate::legacy_matrices::convert(self.active_catalog_mut());
        arrays || row_types || renumbered || ext_numbered || triggers || matrices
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
        // allocate indexes that the legacy numbering did not expose
        indexes::sync_catalog_index_oids(cat);
        true
    }

    /// Give every index-shaped object an OID and forget those gone: run
    /// after each statement that can add, drop or rename one, since they
    /// come to exist in many places below the catalog.
    pub(crate) fn sync_index_oids(&mut self) {
        indexes::sync_catalog_index_oids(self.active_catalog_mut());
        self.sync_index_estimates();
    }
}

/// The built-in function `name(args)` names, as its oid and its signature
/// in canonical type names (`lower(text)`). A bare name with several
/// overloads is refused, as PostgreSQL refuses it.
pub(crate) fn builtin_function(
    name: &str,
    args: Option<&[alloc::string::String]>,
) -> Result<Option<(i64, alloc::string::String)>, crate::EngineError> {
    builtin_proc(name, args, &["f", "w"])
}

/// [`builtin_function`] for a GRANT, which names an aggregate the same way.
pub(crate) fn builtin_routine(
    name: &str,
    args: Option<&[alloc::string::String]>,
) -> Result<Option<(i64, alloc::string::String)>, crate::EngineError> {
    builtin_proc(name, args, &["f", "w", "a"])
}

fn builtin_proc(
    name: &str,
    args: Option<&[alloc::string::String]>,
    kinds: &[&str],
) -> Result<Option<(i64, alloc::string::String)>, crate::EngineError> {
    let bare = match name.split_once(spg_sql::namespace::SEP) {
        Some((schema, bare)) if schema.eq_ignore_ascii_case("pg_catalog") => bare,
        Some(_) => return Ok(None),
        None => name,
    };
    let wanted: Option<alloc::vec::Vec<u32>> = args.map(|types| {
        let canonical = canonical_arg_types(&types.join(","));
        canonical
            .split(',')
            .filter(|t| !t.is_empty())
            .map(|t| {
                crate::conversions::regtype_name_to_oid(t)
                    .and_then(|o| u32::try_from(o).ok())
                    .unwrap_or(0)
            })
            .collect()
    });
    let mut found = builtin_routines()
        .filter(|(_, n, kind, _)| *n == bare && kinds.contains(kind))
        .map(|(oid, _, _, types)| (oid, types))
        .filter(|(_, types)| wanted.as_deref().is_none_or(|w| w == *types));
    let Some((oid, types)) = found.next() else {
        return Ok(None);
    };
    if found.next().is_some() {
        return Err(crate::EngineError::Unsupported(alloc::format!(
            "function name \"{bare}\" is not unique\nHINT:  Specify the argument list to select the function unambiguously."
        )));
    }
    Ok(Some((oid, signature(bare, types))))
}

fn signature(bare: &str, types: &[u32]) -> alloc::string::String {
    let shown: alloc::vec::Vec<&str> = types
        .iter()
        .map(|t| crate::conversions::regtype_oid_to_name(i64::from(*t)).unwrap_or("-"))
        .collect();
    alloc::format!("{bare}({})", shown.join(", "))
}

/// Built-in `oid` as a dependency line names it: `lower(text)`.
pub(crate) fn builtin_signature(oid: u32) -> Option<alloc::string::String> {
    let (_, name, _, types) = builtin_routines().find(|p| p.0 == i64::from(oid))?;
    Some(signature(name, types))
}

/// Every built-in `pg_proc` row the lists hold: `(oid, name, kind, nargs,
/// rettype)`. The set-returning ones the lists leave out are not here.
pub(crate) fn listed_procs()
-> impl Iterator<Item = &'static (i64, &'static str, &'static str, i32, i64)> {
    PG_PROC_FUNCS
        .iter()
        .chain(super::type_procs::FUNCS)
        .chain(super::type_io_rows::FUNCS)
        .chain(super::selectivity_procs::FUNCS)
        .chain(super::agg_support_procs::FUNCS)
        .chain(super::ri_triggers::FUNCS)
        .chain(super::unique_triggers::FUNCS)
        .chain(super::lo_procs::FUNCS)
        .chain(super::implemented_procs::FUNCS)
        .chain(super::variadic_procs::FUNCS)
}

/// The built-in routines a GRANT or a call can name, with their argument
/// types: oid, name, kind (`f`, `w`, `a`), types. The set-returning ones
/// the main list leaves out, and the conversion functions, are among them.
pub(crate) fn builtin_routines()
-> impl Iterator<Item = (i64, &'static str, &'static str, &'static [u32])> {
    let listed = listed_procs().filter_map(|(oid, name, kind, nargs, _)| {
        let none: &'static [u32] = &[];
        let types = super::proc_argtypes::proc_argtypes(*oid).or((*nargs == 0).then_some(none))?;
        Some((*oid, *name, *kind, types))
    });
    let unlisted = (super::srf_procs::SRFS.iter())
        .filter(|s| !listed_procs().any(|f| f.0 == s.oid))
        .map(|s| (s.oid, s.name, "f", s.args));
    listed
        .chain(unlisted)
        .chain(super::pg_conversion::conversion_routines())
}

/// Whether some `pg_catalog` function is called `name`, whatever it takes.
pub(crate) fn has_builtin_named(name: &str) -> bool {
    !crate::eval::functions::info_schema_helpers::is_helper(name)
        && PG_PROC_FUNCS
            .iter()
            .any(|(_, n, kind, ..)| n.eq_ignore_ascii_case(name) && matches!(*kind, "f" | "w"))
}

/// Whether `name(args)` names one built-in function.
pub(crate) fn is_builtin_function(name: &str, args: Option<&[alloc::string::String]>) -> bool {
    matches!(builtin_function(name, args), Ok(Some(_)))
}

/// Whether a built-in aggregate `name` takes exactly the argument types
/// `oids`.
pub(crate) fn builtin_aggregate_takes(name: &str, oids: &[u32]) -> bool {
    PG_PROC_FUNCS
        .iter()
        .filter(|(_, n, kind, ..)| *n == name && *kind == "a")
        .any(|(oid, ..)| super::proc_argtypes::proc_argtypes(*oid) == Some(oids))
}

impl crate::Engine {
    /// The function a fastpath call names by `oid`: how SQL calls it, the
    /// types it takes and the type it returns; `None` for no such function.
    #[must_use]
    pub fn fastpath_function(
        &self,
        oid: u32,
    ) -> Option<(alloc::string::String, alloc::vec::Vec<u32>, u32)> {
        let cat = self.active_catalog();
        if let Some(f) = user_function_for_oid(cat, i64::from(oid)) {
            let call = spg_sql::namespace::written_sql(&f.name, true);
            let returns = u32::try_from(declared_return_oid(cat, &f.returns)).unwrap_or(0);
            return Some((call, declared_arg_oids(cat, &f.args_repr), returns));
        }
        let (_, name, _, types) =
            builtin_routines().find(|p| p.0 == i64::from(oid) && p.2 != "a")?;
        let returns = listed_procs()
            .find(|p| p.0 == i64::from(oid))
            .map_or(0, |p| p.4);
        let call = alloc::format!(
            "pg_catalog.{}",
            spg_sql::namespace::written_sql(name, false)
        );
        Some((call, types.to_vec(), u32::try_from(returns).unwrap_or(0)))
    }
}
