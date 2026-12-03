//! What `CREATE TABLE` and `ALTER TABLE` do beside the table itself.

use alloc::vec::Vec;

use spg_sql::ast::{AlterTableStatement, AlterTableTarget as T, ColumnDef, CreateTableStatement};
use spg_storage::{Catalog, OidClass};

use super::commands::{INDEXES, SEQUENCES};
use super::context::{Address, Done};
use super::objects::{Registered, made};
use crate::Engine;
use crate::system_catalog as sc;

impl Engine {
    /// The sequences a command made; a serial column's number in the
    /// registry names none once the column has a sequence of its own.
    pub(super) fn sequences_made(&self, was: &Registered, now: &Registered) -> Vec<Address> {
        let cat = self.active_catalog();
        let mut made = made(was, now, &SEQUENCES);
        made.retain(|at| sc::relation_key_for_oid(cat, at.1).is_some());
        made
    }

    /// `CREATE TABLE`: its columns' sequences, the table, what `LIKE`
    /// copied, its keys' indexes, its foreign keys, then the sequences
    /// again as they were given to their columns.
    pub(super) fn table_created(
        &self,
        s: &CreateTableStatement,
        before: &Catalog,
        (was, now): (&Registered, &Registered),
    ) -> Vec<Done> {
        const TAG: &str = "CREATE TABLE";
        let Some(&table) = made(was, now, &[OidClass::Table]).first() else {
            return Vec::new();
        };
        let mut done = alloc::vec![Done::Object {
            tag: TAG,
            at: table
        }];
        let altered = Done::Object {
            tag: "ALTER TABLE",
            at: table,
        };
        if s.partition_of.is_none() {
            if s.like_specs.iter().any(|l| like_alters(before, l)) {
                done.push(altered.clone());
            }
            // the primary key's index first
            let mut indexes = made(was, now, &INDEXES);
            let all = sc::catalog_indexes(self.active_catalog());
            let primary = |at: &Address| all.iter().any(|ix| ix.oid == at.1 && ix.is_primary);
            indexes.sort_by_key(|at| !primary(at));
            done.extend(indexes.into_iter().map(|at| Done::Object {
                tag: "CREATE INDEX",
                at,
            }));
            let cat = self.active_catalog();
            let keyed = sc::relation_key_for_oid(cat, table.1)
                .and_then(|k| cat.get_by_key(&k))
                .is_some_and(|t| !t.schema().foreign_keys.is_empty());
            if keyed {
                done.push(altered);
            }
        }
        let sequences = self.sequences_made(was, now);
        let each = |tag| sequences.iter().map(move |&at| Done::Object { tag, at });
        each("CREATE SEQUENCE")
            .chain(done)
            .chain(each("ALTER SEQUENCE"))
            .collect()
    }
}

/// `ALTER TABLE`, listed once and once more after each sequence it makes,
/// which its column is given in the end.
pub(super) fn table_altered(
    s: &AlterTableStatement,
    tag: &'static str,
    table: Address,
    sequences: &[Address],
) -> Vec<Done> {
    const CREATED: &str = "CREATE SEQUENCE";
    const GIVEN: &str = "ALTER SEQUENCE";
    let object = |tag, at| Done::Object { tag, at };
    let serial = |c: &ColumnDef| c.auto_increment || c.identity.is_some();
    // drops and type changes come ahead of every added column
    let before_added = s.targets.iter().any(|t| {
        matches!(
            t,
            T::DropColumn { .. }
                | T::DropForeignKey { .. }
                | T::AlterColumnType { .. }
                | T::AlterColumnDropNotNull { .. }
        )
    });
    let plain_first = (s.targets.iter())
        .find_map(|t| match t {
            T::AddColumn { column, .. } => Some(!serial(column)),
            _ => None,
        })
        .unwrap_or(false);
    let mut left = sequences.iter();
    let (mut done, mut last) = (Vec::new(), Vec::new());
    for t in &s.targets {
        match t {
            T::AddColumn { column, .. } if serial(column) => {
                let Some(&at) = left.next() else { continue };
                if done.is_empty() && (before_added || plain_first) {
                    done.push(object(tag, table));
                }
                done.extend([object(CREATED, at), object(tag, table)]);
                last.push(object(GIVEN, at));
            }
            T::AlterColumnAddIdentity { .. } => {
                let Some(&at) = left.next() else { continue };
                done.extend([object(CREATED, at), object(GIVEN, at), object(tag, table)]);
            }
            _ => {}
        }
    }
    if done.is_empty() {
        done.push(object(tag, table));
    }
    done.append(&mut last);
    done
}

/// Whether `LIKE` copies a default, a generation expression or a CHECK,
/// each added to the new table after it is made.
fn like_alters(before: &Catalog, like: &spg_sql::ast::LikeSpec) -> bool {
    let Some(t) = before.get(&like.source) else {
        return false;
    };
    let (schema, o) = (t.schema(), like.options);
    let any = |f: fn(&spg_storage::ColumnSchema) -> bool| schema.columns.iter().any(f);
    (o.defaults && any(|c| c.default.is_some() || c.runtime_default.is_some() || c.auto_increment))
        || (o.generated && any(|c| c.generated_stored_expr.is_some()))
        || (o.constraints && !schema.checks.is_empty())
}
