//! The catalogs objects are named from, each synthesized once for one round
//! of naming.

use alloc::collections::BTreeMap;
use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec::Vec;
use core::cell::RefCell;

use spg_storage::{ColumnSchema, Row, Value};

use super::int;
use crate::Engine;

/// A synthesized catalog's rows, and the place of a column in them.
pub(crate) struct Rows {
    names: Vec<String>,
    pub(crate) rows: Vec<Row<'static>>,
}

impl Rows {
    pub(crate) fn new((schema, rows): (Vec<ColumnSchema>, Vec<Row<'static>>)) -> Self {
        Self {
            names: schema.into_iter().map(|c| c.name).collect(),
            rows,
        }
    }

    pub(super) fn find(&self, oid: i64) -> Option<&Row<'static>> {
        let at = self.names.iter().position(|n| n == "oid")?;
        self.rows.iter().find(|r| int(&r.values[at]) == Some(oid))
    }

    pub(crate) fn get<'r>(&self, row: &'r Row<'static>, col: &str) -> Option<&'r Value<'static>> {
        self.names
            .iter()
            .position(|n| n == col)
            .map(|i| &row.values[i])
    }

    /// The oid in column `col` of `row`; 0 for none.
    pub(crate) fn oid(&self, row: &Row<'static>, col: &str) -> i64 {
        self.get(row, col).and_then(int).unwrap_or(0)
    }
}

#[derive(Default)]
pub(crate) struct Catalogs(RefCell<BTreeMap<&'static str, Rc<Rows>>>);

impl Catalogs {
    /// The rows of `name`, one of the catalogs an address can be in.
    pub(crate) fn rows(&self, engine: &Engine, name: &'static str) -> Option<Rc<Rows>> {
        if let Some(held) = self.0.borrow().get(name) {
            return Some(held.clone());
        }
        let made = Rc::new(Rows::new(synthesized(engine, name)?));
        self.0.borrow_mut().insert(name, made.clone());
        Some(made)
    }
}

fn synthesized(engine: &Engine, name: &str) -> Option<(Vec<ColumnSchema>, Vec<Row<'static>>)> {
    use crate::system_catalog as sc;
    let cat = engine.active_catalog();
    let roles = || crate::role_directory::RoleDirectory::of(engine);
    Some(match name {
        "pg_extension" => sc::synth_pg_extension(cat, None),
        "pg_language" => sc::synth_pg_language(cat),
        "pg_am" => sc::synth_pg_am(cat),
        "pg_collation" => sc::synth_pg_collation(cat, &roles()),
        "pg_constraint" => sc::synth_pg_constraint_listed(cat),
        "pg_trigger" => sc::synth_pg_trigger(cat),
        "pg_attrdef" => sc::synth_pg_attrdef(cat),
        "pg_rewrite" => sc::synth_pg_rewrite(cat),
        "pg_policy" => sc::synth_pg_policy(cat, &roles()),
        "pg_operator" => sc::synth_pg_operator(cat, &roles()),
        "pg_cast" => sc::synth_pg_cast(cat),
        "pg_conversion" => sc::synth_pg_conversion(cat, &roles()),
        "pg_statistic_ext" => sc::synth_pg_statistic_ext(cat, &roles()),
        "pg_ts_dict" => sc::synth_pg_ts_dict(cat, &roles()),
        "pg_ts_config" => sc::synth_pg_ts_config(cat, &roles()),
        "pg_default_acl" => crate::default_privileges::synth_pg_default_acl(engine),
        "pg_publication" => engine.publication_catalog("__spg_pg_publication")?,
        "pg_publication_rel" => engine.publication_catalog("__spg_pg_publication_rel")?,
        "pg_publication_namespace" => {
            engine.publication_catalog("__spg_pg_publication_namespace")?
        }
        _ => return None,
    })
}
