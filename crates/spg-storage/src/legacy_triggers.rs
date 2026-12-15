//! A trigger or rule in an image from before `FILE_VERSION` 108 names its
//! table as the statement wrote it, without its database and often without
//! its schema; one made now names it by the table's key, which is what it is
//! found by. Read in, it goes to the table of that name, before the log on
//! top of the image fires it.

use alloc::string::String;
use alloc::vec::Vec;

use crate::Catalog;
use spg_sql::namespace::{PUBLIC, bare_of, database_of, is_qualified, schema_of};

impl Catalog {
    /// Give each trigger and rule its table's key. The release that wrote
    /// the image fired one in every database that has a table of the name it
    /// has, so each gets its own; in a database, a name written without its
    /// schema is `public`'s table, or, when that has none, each other
    /// schema's.
    pub(crate) fn key_legacy_triggers(&mut self) {
        let relations: Vec<String> = (self.iter_tables().map(|t| t.schema().name.clone()))
            .chain(self.views_all().keys().cloned())
            .collect();
        *self.triggers_mut() = keyed(self.triggers(), &relations, |t| &mut t.table);
        *self.rules_mut() = keyed(self.rules(), &relations, |r| &mut r.table);
    }
}

/// `all` with a copy for each table its name reaches, or as it is for none.
fn keyed<T: Clone>(all: &[T], relations: &[String], table: fn(&mut T) -> &mut String) -> Vec<T> {
    let mut out = Vec::new();
    for old in all {
        let written = table(&mut old.clone()).clone();
        let before = out.len();
        for key in relations.iter().filter(|k| names(&written, k, relations)) {
            let mut new = old.clone();
            table(&mut new).clone_from(key);
            out.push(new);
        }
        if out.len() == before {
            out.push(old.clone());
        }
    }
    out
}

/// Does `written` name the relation keyed `key`?
fn names(written: &str, key: &str, relations: &[String]) -> bool {
    if database_of(written).is_some() || bare_of(written) != bare_of(key) {
        return written == key;
    }
    if is_qualified(written) || schema_of(key) == PUBLIC {
        return schema_of(written) == schema_of(key);
    }
    !relations.iter().any(|k| {
        bare_of(k) == bare_of(key) && schema_of(k) == PUBLIC && database_of(k) == database_of(key)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ColumnSchema, DataType, RuleDef, TableSchema, TriggerDef};

    fn trigger(table: &str) -> TriggerDef {
        TriggerDef {
            name: "x".into(),
            table: table.into(),
            timing: "AFTER".into(),
            events: alloc::vec!["INSERT".into()],
            for_each: "ROW".into(),
            function: "f".into(),
            update_columns: Vec::new(),
            enabled: b'O',
            when_condition: String::new(),
            old_table: String::new(),
            new_table: String::new(),
            mysql: None,
        }
    }

    fn read_back(tables: &[&str], on: &str, version: u8) -> Vec<String> {
        let mut c = Catalog::new();
        for t in tables {
            let a = ColumnSchema::new("a", DataType::Int, true);
            c.create_table(TableSchema::new(*t, alloc::vec![a]))
                .unwrap();
        }
        c.triggers_mut().push(trigger(on));
        c.rules_mut().push(RuleDef {
            name: "r".into(),
            table: on.into(),
            event: "DELETE".into(),
            instead: true,
            when_condition: String::new(),
            commands: Vec::new(),
            enabled: b'O',
        });
        let back = Catalog::deserialize(&c.serialize_at(version)).unwrap();
        let on: Vec<String> = back.triggers().iter().map(|t| t.table.clone()).collect();
        let rules: Vec<String> = back.rules().iter().map(|r| r.table.clone()).collect();
        assert_eq!(on, rules);
        on
    }

    #[test]
    fn an_older_trigger_goes_to_the_tables_its_name_reached() {
        let cases: [(&[&str], &str, &[&str]); 5] = [
            (&["t", "sa\0t"], "t", &["t"]),
            (&["t", "d\0public\0t"], "t", &["t", "d\0public\0t"]),
            (&["k", "sa\0t", "d\0sb\0t"], "t", &["sa\0t", "d\0sb\0t"]),
            (&["t", "sa\0t", "d\0sa\0t"], "sa\0t", &["sa\0t", "d\0sa\0t"]),
            (&["t"], "gone", &["gone"]),
        ];
        for (tables, on, want) in cases {
            assert_eq!(read_back(tables, on, 105), want, "{on:?} of {tables:?}");
        }
        assert_eq!(read_back(&["t", "d\0public\0t"], "t", 152), ["t"]);
    }
}
