//! 8.0.3 — `CREATE EXTENSION` and `DROP EXTENSION` install and remove.
//!
//! Both statements only checked a name against the list of extensions this
//! build provides, and `pg_extension` listed that whole list. So a database
//! that created no extension reported five, and `pg_dump` wrote a
//! `CREATE EXTENSION` for each — which PostgreSQL then refused for `vector`
//! (not installed there) and for `pgcrypto` in `pg_catalog`
//! (`gen_random_uuid` already exists). sentori's §4.4.
//!
//! An extension this build does not provide is still accepted with a
//! WARNING (round 697's resolution: refusing would stop a dump restoring
//! into SPG), and is recorded like any other — the database did ask for
//! it, and a dump taken from here restores it into PostgreSQL, where it
//! can be installed.

extern crate alloc;

use alloc::format;
use alloc::string::String;

use crate::{Engine, EngineError};

mod uninstalled;
pub(crate) use uninstalled::uninstalled_call;

/// Every database has PL/pgSQL; PG lists it in `pg_extension` without
/// anyone creating it, in `pg_catalog`.
pub(crate) const ALWAYS_INSTALLED: &str = "plpgsql";

/// The flag an empty leading name carries (see `ValidateOnlyKind`).
fn split_flag(names: &[String]) -> (bool, &[String]) {
    match names.split_first() {
        Some((first, rest)) if first.is_empty() => (true, rest),
        _ => (false, names),
    }
}

impl Engine {
    /// `CREATE EXTENSION [IF NOT EXISTS] e [SCHEMA s]`. `true` when the
    /// catalog changed.
    pub(crate) fn exec_create_extension(&mut self, names: &[String]) -> Result<bool, EngineError> {
        let (if_not_exists, operands) = split_flag(names);
        let Some(name) = operands.first() else {
            return Ok(false);
        };
        let installed =
            name == ALWAYS_INSTALLED || self.active_catalog().extensions().contains_key(name);
        if installed {
            let message = format!("extension \"{name}\" already exists");
            if if_not_exists {
                self.notice(format!("{message}, skipping"));
                return Ok(false);
            }
            return Err(EngineError::Unsupported(message));
        }
        // PG installs into the schema named, else the first schema on the
        // search path that exists — `public` in every SPG session.
        let schema = operands.get(1).map_or("public", String::as_str);
        if !self.active_catalog().schema_exists(schema) {
            return Err(EngineError::Unsupported(format!(
                "schema \"{schema}\" does not exist"
            )));
        }
        if !crate::system_catalog::INSTALLED_EXTENSIONS
            .iter()
            .any(|(e, _)| e == name)
        {
            self.warning(format!(
                "extension \"{name}\" is not provided by this build; SPG \
                 accepts the statement so a dump restores, but nothing \
                 that extension supplies will be available"
            ));
        }
        let (name, schema) = (name.clone(), String::from(schema));
        let changed = self.active_catalog_mut().install_extension(&name, &schema);
        let types = crate::system_catalog::extension_types::type_keys(&name, &schema);
        self.active_catalog_mut().number_types(&types);
        let role = String::from(self.current_role());
        self.active_catalog_mut()
            .set_extension_owner(&name, Some(&role));
        // 9.0.0 — PostgreSQL's parameters arrive with the shared library,
        // and `CREATE EXTENSION` is what loads it: measured on 18.6, the
        // creating session answers `SHOW pg_trgm.similarity_threshold`
        // with 0.3 while a LATER session that has not called the
        // extension still says the parameter is unrecognised. Seeding
        // them here gives the creating session the same three defaults.
        if name.eq_ignore_ascii_case("pg_trgm") {
            for (guc, default) in PG_TRGM_THRESHOLDS {
                self.set_session_param(
                    String::from(*guc),
                    spg_sql::ast::SetValue::String(String::from(*default)),
                );
            }
        }
        Ok(changed && self.catalog_change_is_committed())
    }

    /// `DROP EXTENSION [IF EXISTS] e [, …]`. `true` when the catalog
    /// changed. PG checks every name before dropping any, so a missing one
    /// without `IF EXISTS` drops nothing.
    pub(crate) fn exec_drop_extension(&mut self, names: &[String]) -> Result<bool, EngineError> {
        let (if_exists, operands) = split_flag(names);
        // a trailing empty name is CASCADE
        let (cascade, operands) = match operands.split_last() {
            Some((last, rest)) if last.is_empty() => (true, rest),
            _ => (false, operands),
        };
        let mut present: alloc::vec::Vec<String> = alloc::vec::Vec::new();
        for name in operands {
            // PG drops PL/pgSQL when nothing depends on it (measured). SPG's
            // PL/pgSQL is not an installed extension but the engine itself,
            // so the statement succeeds, says so, and the language stays.
            if name == ALWAYS_INSTALLED {
                self.warning(format!(
                    "extension \"{name}\" is built into SPG and was not removed"
                ));
                continue;
            }
            if self.active_catalog().extensions().contains_key(name) {
                let owner = self.active_catalog().extension_owner(name);
                self.require_owner(owner, || format!("extension {name}"))?;
                present.push(name.clone());
            } else if if_exists {
                self.notice(format!("extension \"{name}\" does not exist, skipping"));
            } else {
                return Err(EngineError::Unsupported(format!(
                    "extension \"{name}\" does not exist"
                )));
            }
        }
        for name in &present {
            self.settle_extension_uses(name, cascade)?;
        }
        let mut changed = false;
        for name in present {
            let cat = self.active_catalog_mut();
            // another database's install in the same schema numbers the same types
            if let Some(schema) = cat.extensions().get(&name).cloned()
                && !cat.extension_installed_elsewhere(&name, &schema)
            {
                cat.forget_types(&crate::system_catalog::extension_types::type_keys(
                    &name, &schema,
                ));
            }
            changed |= cat.uninstall_extension(&name);
            cat.set_extension_owner(&name, None);
        }
        Ok(changed && self.catalog_change_is_committed())
    }

    /// The columns holding a type `extension` brings: the drop is refused
    /// while there are any, and with CASCADE takes them first.
    fn settle_extension_uses(&mut self, extension: &str, cascade: bool) -> Result<(), EngineError> {
        use crate::system_catalog::extension_types::{extension_of, type_of};
        let mut uses: alloc::vec::Vec<(String, String, &'static str)> = alloc::vec::Vec::new();
        for t in self.active_catalog().iter_tables() {
            for c in t.schema().columns.iter().rev() {
                // an array of the type depends on the type too
                let (elem, shown) = match c.ty {
                    spg_storage::DataType::ElemArray(e) => (e.scalar(), Some(e.array_pg_name())),
                    other => (other, None),
                };
                if let Some(ty) = type_of(elem).filter(|ty| extension_of(ty) == Some(extension)) {
                    uses.push((t.schema().name.clone(), c.name.clone(), shown.unwrap_or(ty)));
                }
            }
        }
        if uses.is_empty() {
            return Ok(());
        }
        // an array column reaches the type through its array type, which
        // PostgreSQL reports ahead of the type's own columns
        uses.sort_by_key(|(.., ty)| !ty.ends_with("[]"));
        let shown = |table: &str, column: &str| {
            format!(
                "{column} of table {}",
                spg_sql::namespace::display_key(table)
            )
        };
        if !cascade {
            let detail: alloc::vec::Vec<String> = uses
                .iter()
                .map(|(t, c, ty)| format!("column {} depends on type {ty}", shown(t, c)))
                .collect();
            return Err(EngineError::Unsupported(format!(
                "cannot drop extension {extension} because other objects depend on it\n\
                 DETAIL:  {}\nHINT:  Use DROP ... CASCADE to drop the dependent objects too.",
                detail.join("\n")
            )));
        }
        let listed: alloc::vec::Vec<(&'static str, String)> = uses
            .iter()
            .map(|(t, c, _)| ("column", shown(t, c)))
            .collect();
        self.notice_cascade(&listed);
        for (table, column, _) in uses {
            let reach = crate::ddl::drop_column_deps::Reach::FromParent;
            self.drop_column_from(&table, column, true, true, reach)?;
        }
        Ok(())
    }
}

/// 9.0.0 — the functions PostgreSQL supplies only through an extension,
/// and which one.
///
/// SPG implements them all natively, which is why they answered on a
/// database that had installed nothing. PostgreSQL's answer there is
/// `function <name>(…) does not exist`, and a client probes with
/// exactly that call to decide whether the extension is present.
///
/// The list is the functions SPG HAS; a name absent from it is not an
/// extension's, so nothing else changes.
const EXTENSION_FUNCTIONS: &[(&str, &str)] = &[
    // uuid-ossp. `gen_random_uuid` is NOT here: PostgreSQL 13 moved it
    // into core, measured on 18.6.
    ("uuid_generate_v1", "uuid-ossp"),
    ("uuid_generate_v1mc", "uuid-ossp"),
    ("uuid_generate_v3", "uuid-ossp"),
    ("uuid_generate_v4", "uuid-ossp"),
    ("uuid_generate_v5", "uuid-ossp"),
    ("uuid_nil", "uuid-ossp"),
    ("uuid_ns_dns", "uuid-ossp"),
    ("uuid_ns_oid", "uuid-ossp"),
    ("uuid_ns_url", "uuid-ossp"),
    ("uuid_ns_x500", "uuid-ossp"),
    // the extension types' send functions
    ("vector_send", "vector"),
    ("halfvec_send", "vector"),
    ("hstore_send", "hstore"),
    ("akeys", "hstore"),
    ("avals", "hstore"),
    ("defined", "hstore"),
    ("delete", "hstore"),
    ("exist", "hstore"),
    ("hstore", "hstore"),
    ("hstore_to_array", "hstore"),
    ("hstore_to_json", "hstore"),
    ("hstore_to_json_loose", "hstore"),
    ("hstore_to_jsonb", "hstore"),
    ("hstore_to_jsonb_loose", "hstore"),
    ("hstore_to_matrix", "hstore"),
    ("isdefined", "hstore"),
    ("isexists", "hstore"),
    ("slice", "hstore"),
    ("tconvert", "hstore"),
    ("skeys", "hstore"),
    ("svals", "hstore"),
    ("each", "hstore"),
    ("populate_record", "hstore"),
    // pg_trgm.
    ("similarity", "pg_trgm"),
    ("show_trgm", "pg_trgm"),
    ("word_similarity", "pg_trgm"),
    ("strict_word_similarity", "pg_trgm"),
    ("show_limit", "pg_trgm"),
    ("set_limit", "pg_trgm"),
    // The ten wrapper functions pg_trgm's operators are built from. PG
    // exposes them by name too, so a client that calls one on a database
    // without the extension gets the same refusal.
    ("similarity_op", "pg_trgm"),
    ("similarity_dist", "pg_trgm"),
    ("word_similarity_op", "pg_trgm"),
    ("word_similarity_commutator_op", "pg_trgm"),
    ("word_similarity_dist_op", "pg_trgm"),
    ("word_similarity_dist_commutator_op", "pg_trgm"),
    ("strict_word_similarity_op", "pg_trgm"),
    ("strict_word_similarity_commutator_op", "pg_trgm"),
    ("strict_word_similarity_dist_op", "pg_trgm"),
    ("strict_word_similarity_dist_commutator_op", "pg_trgm"),
];

/// 9.0.0 — pg_trgm's three thresholds and the values PostgreSQL 18.6
/// gives them. `show_limit()` and every `*_op` operator read the first.
pub(crate) const PG_TRGM_THRESHOLDS: &[(&str, &str)] = &[
    ("pg_trgm.similarity_threshold", "0.3"),
    ("pg_trgm.word_similarity_threshold", "0.6"),
    ("pg_trgm.strict_word_similarity_threshold", "0.5"),
];

/// The extension a function comes from, if it comes from one.
pub(crate) fn supplying_extension(name: &str) -> Option<&'static str> {
    EXTENSION_FUNCTIONS
        .iter()
        .find(|(f, _)| f.eq_ignore_ascii_case(name))
        .map(|(_, e)| *e)
        .or_else(|| crate::eval::pgvector::supplies(name).then_some("vector"))
}
