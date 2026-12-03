//! `ALTER SEQUENCE … RENAME TO` and `SET SCHEMA`: what names the sequence
//! follows it. PostgreSQL keeps a `regclass` constant by OID, so a column's
//! default, a view and any other stored expression go on drawing from the
//! same sequence; here the constant is text and is written again.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::namespace::{bare_of, database_of, schema_of};
use spg_storage::{Catalog, StorageError, Table};

use crate::sequence::identity::identity_sequence_key;
use crate::sequence::names::{self, bound_name, nextval_default, temp_prefix};
use crate::{Engine, EngineError};

/// The sequence keyed `old`, now `new`; `before` is the catalog it was still
/// `old` in, which says what a name in stored text means.
struct Renamed<'a> {
    before: &'a Catalog,
    old: &'a str,
    new: &'a str,
}

impl Renamed<'_> {
    /// The name `written` in the text of relation `at`, as it is now.
    fn name(&self, written: &str, at: &str) -> Option<String> {
        let db = database_of(self.old);
        let means = names::sequence_stored_in(self.before, written, at, db);
        (means.as_deref() == Some(self.old)).then(|| bound_name(self.new))
    }

    /// `text`, kept for relation `at`, with the sequence named as it is now;
    /// `None` when it does not name it.
    fn text(&self, text: &str, at: &str) -> Option<String> {
        names::renamed_in(text, &|written| self.name(written, at))
    }

    fn edit(&self, slot: &mut String, at: &str) -> bool {
        let now = self.text(slot, at);
        let changed = now.is_some();
        if let Some(t) = now {
            *slot = t;
        }
        changed
    }

    fn named_in(&self, t: &Table) -> bool {
        let schema = t.schema();
        let checks = schema.checks.iter().map(|c| &c.expr);
        let policies = (schema.policies.iter())
            .flat_map(|p| p.using_expr.iter().chain(p.with_check_expr.as_ref()));
        let columns = schema.columns.iter().flat_map(|c| {
            (c.generated_stored_expr.iter())
                .chain(c.default_text.as_ref())
                .chain(c.runtime_default.as_ref())
        });
        let indices = t.indices().iter().flat_map(|i| {
            (i.expression.iter())
                .chain(i.extra_expressions.iter().flatten())
                .chain(i.partial_predicate.as_ref())
        });
        (checks.chain(policies).chain(columns).chain(indices))
            .any(|e| self.text(e, &schema.name).is_some())
    }

    fn table(&self, t: &mut Table) {
        let at = t.schema().name.clone();
        let schema = t.schema_mut();
        for c in &mut schema.checks {
            self.edit(&mut c.expr, &at);
        }
        for p in &mut schema.policies {
            for e in p.using_expr.iter_mut().chain(p.with_check_expr.as_mut()) {
                self.edit(e, &at);
            }
        }
        for c in &mut schema.columns {
            let texts = [
                &mut c.generated_stored_expr,
                &mut c.default_text,
                &mut c.runtime_default,
            ];
            for e in texts.into_iter().flatten() {
                self.edit(e, &at);
            }
        }
        for i in t.indices_mut() {
            let keys = i.expression.iter_mut();
            let more = i.extra_expressions.iter_mut().flatten();
            for e in keys.chain(more).chain(i.partial_predicate.as_mut()) {
                self.edit(e, &at);
            }
        }
    }

    /// Can the text of relation `key` name the sequence? A temporary
    /// relation's key does not say its session's database: another
    /// session's is taken to be in the only one with a sequence so called.
    fn here(&self, key: &str) -> bool {
        let Some(prefix) = temp_prefix(key) else {
            return database_of(key) == database_of(self.old);
        };
        if temp_prefix(self.old).is_some()
            || self.before.temp_name_for("").as_deref() == Some(prefix)
        {
            return true;
        }
        let name = |k: &str| (String::from(schema_of(k)), String::from(bare_of(k)));
        let called = |k: &&String| name(k) == name(self.old);
        self.before.sequences_all().keys().filter(called).count() == 1
    }

    /// Only what names the sequence is written: an untouched table must not
    /// look changed by the transaction.
    fn follow(&self, cat: &mut Catalog) {
        let tables: Vec<String> = (cat.iter_tables())
            .filter(|t| self.here(&t.schema().name) && self.named_in(t))
            .map(|t| t.schema().name.clone())
            .collect();
        for key in tables {
            if let Some(t) = cat.get_by_key_mut(&key) {
                self.table(t);
            }
        }
        let names = |at: &str, text: &str| self.here(at) && self.text(text, at).is_some();
        if (cat.triggers().iter()).any(|t| names(&t.table, &t.when_condition)) {
            for t in cat
                .triggers_mut()
                .iter_mut()
                .filter(|t| self.here(&t.table))
            {
                self.edit(&mut t.when_condition, &t.table);
            }
        }
        if (cat.rules().iter()).any(|r| {
            names(&r.table, &r.when_condition) || r.commands.iter().any(|c| names(&r.table, c))
        }) {
            for r in cat.rules_mut().iter_mut().filter(|r| self.here(&r.table)) {
                self.edit(&mut r.when_condition, &r.table);
                for c in &mut r.commands {
                    self.edit(c, &r.table);
                }
            }
        }
        self.follow_in_domains(cat);
        self.follow_in_views(cat);
    }

    fn follow_in_domains(&self, cat: &mut Catalog) {
        let domains: Vec<_> = (cat.domain_types().values())
            .filter_map(|d| {
                let mut d = d.clone();
                let at = d.name.clone();
                let mut changed = (d.default.as_mut()).is_some_and(|e| self.edit(e, &at));
                for c in &mut d.checks {
                    changed |= self.edit(&mut c.expr, &at);
                }
                changed.then_some(d)
            })
            .collect();
        for d in domains {
            cat.replace_domain_type(d);
        }
    }

    fn follow_in_views(&self, cat: &mut Catalog) {
        let views: Vec<(String, String)> = (cat.views_all().iter())
            .filter(|(k, _)| self.here(k))
            .filter_map(|(k, d)| Some((k.clone(), self.text(&d.body, k)?)))
            .collect();
        for (key, body) in views {
            cat.set_view_body(&key, body);
        }
        let materialized: Vec<(String, String)> = (cat.materialized_views().iter())
            .filter(|(k, _)| self.here(k))
            .filter_map(|(k, body)| Some((k.clone(), self.text(body, k)?)))
            .collect();
        for (key, body) in materialized {
            cat.set_materialized_view_body(&key, body);
        }
        let mut defaults: Vec<(u32, u16, String)> = Vec::new();
        for key in cat.views_all().keys().filter(|k| self.here(k)) {
            let Some(oid) = cat.oid_of(spg_storage::OidClass::View, key) else {
                continue;
            };
            for (at, text) in cat.view_defaults_of(oid) {
                defaults.extend(self.text(text, key).map(|t| (oid, *at, t)));
            }
        }
        for (oid, at, text) in defaults {
            cat.set_view_default(oid, at, Some(text));
        }
    }
}

impl Engine {
    /// The sequence keyed `old` becomes `new`, and what names it follows.
    pub(super) fn rename_sequence(&mut self, old: &str, new: &str) -> Result<(), EngineError> {
        // what the running statement drew is held under the old name
        self.write_out_draws();
        let before = self.active_catalog().clone();
        if crate::system_catalog::index_exists(&before, new) {
            let name = String::from(bare_of(new));
            return Err(StorageError::DuplicateTable { name }.into());
        }
        self.active_catalog_mut()
            .rename_sequence(old, new)
            .map_err(EngineError::Storage)?;
        self.draws_renamed(old, new);
        self.name_implied_sequence(old, new);
        keep_identity(&before, self.active_catalog_mut(), old, new);
        let renamed = Renamed {
            before: &before,
            old,
            new,
        };
        renamed.follow(self.active_catalog_mut());
        self.follow_temp_rename(old, new);
        // `SELECT * FROM s` is legal, so a view can read one
        self.rewrite_view_bodies_for_rename(old, new);
        Ok(())
    }

    /// After `ALTER SCHEMA … RENAME TO`: what names a sequence among the
    /// relations `moved` with its schema follows it; `before` is the
    /// catalog as it was.
    pub(super) fn follow_sequence_moves(&mut self, before: &Catalog, moved: &[(String, String)]) {
        let cat = self.active_catalog_mut();
        for (old, new) in moved {
            if cat.sequences_all().contains_key(new) {
                Renamed { before, old, new }.follow(cat);
            }
        }
    }

    /// A serial column counting in the sequence its name implies, `old`,
    /// names it from here on.
    fn name_implied_sequence(&mut self, old: &str, new: &str) {
        let implied = (self.active_catalog().iter_tables())
            .find_map(|t| Some((t.schema().name.clone(), serial_implying(t, old)?)));
        if let Some((key, at)) = implied
            && let Some(t) = self.active_catalog_mut().get_by_key_mut(&key)
        {
            t.schema_mut().columns[at].default_text = Some(nextval_default(new));
        }
    }
}

/// An identity column has no default to name its sequence in: the one it
/// counted in as `old` is written down as `new`.
fn keep_identity(before: &Catalog, cat: &mut Catalog, old: &str, new: &str) {
    let Some((table, column)) = before
        .sequences_all()
        .get(old)
        .and_then(|d| d.owned_by.clone())
    else {
        return;
    };
    let counts = before.get_by_key(&table).is_some_and(|t| {
        (t.schema().columns.iter())
            .find(|c| c.name == column && c.identity.is_some())
            .is_some_and(|c| identity_sequence_key(before, &table, c) == old)
    });
    if counts {
        cat.keep_identity_sequence(&table, &column, new);
    }
}

/// The serial column of `t` whose name implies the sequence keyed `seq`.
fn serial_implying(t: &Table, seq: &str) -> Option<usize> {
    let schema = t.schema();
    let column = (seq.strip_prefix(schema.name.as_str()))
        .and_then(|rest| rest.strip_prefix('_'))
        .and_then(|rest| rest.strip_suffix("_seq"))?;
    (schema.columns.iter()).position(|c| c.name == column && crate::system_catalog::is_serial(c))
}

/// The tables a rename of sequence `name` writes: those that draw from it.
pub(crate) fn tables_naming_sequence<'a>(cat: &'a Catalog, name: &str) -> Vec<&'a Table> {
    if !cat.has_sequence(name) {
        return Vec::new();
    }
    let key = cat.sequence_key(name);
    let seq = Renamed {
        before: cat,
        old: &key,
        new: &key,
    };
    (cat.iter_tables())
        .filter(|t| seq.here(&t.schema().name))
        .filter(|t| serial_implying(t, &key).is_some() || seq.named_in(t))
        .collect()
}
