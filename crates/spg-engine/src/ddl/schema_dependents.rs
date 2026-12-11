//! What outside a schema depends on what the schema holds, for `DROP
//! SCHEMA`: a view in another schema reading its table or calling its
//! function, another table's foreign key to its table, another table's
//! column of its type. PostgreSQL 18.6 names each right after the object
//! it depends on, refuses them under RESTRICT and takes them under
//! CASCADE.

mod operators;
mod routines;

use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::Statement;
use spg_sql::namespace::{display_key, schema_of};
use spg_storage::{OperatorKey, TypeUse};

use super::body_collations::BodyIndex;
use super::drop_schema::{AGGREGATE_MARK, TYPE_MARK};
use crate::{Engine, EngineError};

/// One outside object, the object it depends on, and how it goes.
pub(super) struct Outside {
    pub kind: &'static str,
    pub shown: String,
    pub on: (&'static str, String),
    removal: Removal,
}

enum Removal {
    Relation(String),
    ForeignKey(String, String),
    Column(String, String),
    Field(String, String),
    Default(String, String),
    Function(String),
    Trigger(String, String),
}

impl Engine {
    /// The outside dependents of each listed `(key, kind, shown)`, each
    /// paired with the index of the object it follows.
    pub(super) fn outside_dependents(
        &self,
        schema: &str,
        listed: &[(String, &'static str, String)],
        operators: &BTreeMap<String, OperatorKey>,
        bodies: &BodyIndex,
    ) -> Vec<(usize, Outside)> {
        let mut operator_views = self.schema_operator_views(listed, operators);
        let inside = |k: &str| schema_of(k) == schema;
        let mut seen: Vec<String> = Vec::new();
        let mut out = Vec::new();
        for (at, (key, kind, shown)) in listed.iter().enumerate() {
            let mut add = |o: Outside, id: String| {
                if !seen.contains(&id) {
                    seen.push(id);
                    out.push((at, o));
                }
            };
            let mut views = |deps: Vec<(String, String)>, root: (&'static str, String)| {
                for (view, on) in deps.into_iter().filter(|(v, _)| !inside(v)) {
                    // one reading another held view follows that one
                    if on != *key && inside(&on) {
                        continue;
                    }
                    let on = if on == *key {
                        root.clone()
                    } else {
                        (self.relation_kind(&on), display_key(&on))
                    };
                    let o = Outside {
                        kind: self.relation_kind(&view),
                        shown: if *kind == "operator" {
                            super::shown_relation(self.active_catalog(), &view)
                        } else {
                            display_key(&view)
                        },
                        on,
                        removal: Removal::Relation(view.clone()),
                    };
                    add(o, view);
                }
            };
            let root = (*kind, shown.clone());
            if *kind == "operator" {
                if let Some(deps) = operator_views.remove(&at) {
                    views(deps, root);
                }
            } else if let Some(ty) = key.strip_prefix(TYPE_MARK) {
                self.type_outside(ty, &root, &inside, bodies, &mut add);
            } else if let Some(agg) = key.strip_prefix(AGGREGATE_MARK) {
                let deps = self
                    .views_calling_aggregate(agg)
                    .into_iter()
                    .map(|(_, v)| (v, key.clone()))
                    .collect();
                views(deps, root);
            } else if self.active_catalog().functions().contains_key(key) {
                let deps = self
                    .views_calling_function(key)
                    .into_iter()
                    .map(|v| (v, key.clone()))
                    .collect();
                views(deps, root.clone());
                for (name, table) in self.triggers_calling(key) {
                    let shown = alloc::format!("{name} on table {}", display_key(&table));
                    let id = alloc::format!("{table}\0{name}\0trigger");
                    let removal = Removal::Trigger(name, table.clone());
                    if !inside(&table) {
                        add(
                            Outside {
                                kind: "trigger",
                                shown,
                                on: root.clone(),
                                removal,
                            },
                            id,
                        );
                    }
                }
            } else if *kind == "sequence" {
                for (table, column) in self.columns_defaulting_to(key) {
                    if inside(&table) {
                        continue;
                    }
                    let o = Outside {
                        kind: "default value",
                        shown: alloc::format!(
                            "for column {column} of table {}",
                            display_key(&table)
                        ),
                        on: root.clone(),
                        removal: Removal::Default(table.clone(), column.clone()),
                    };
                    add(o, alloc::format!("{table}\0{column}\0default"));
                }
            } else if *kind != "statistics object" {
                views(self.dependent_views(key), root.clone());
                // a function taking or returning the relation's row type
                for (fkey, fshown) in self.functions_using_row_type(key) {
                    if inside(&fkey) {
                        continue;
                    }
                    let o = Outside {
                        kind: "function",
                        shown: fshown,
                        on: ("type", display_key(key)),
                        removal: Removal::Function(fkey.clone()),
                    };
                    add(o, fkey);
                }
                for (child, con) in self.referencing_foreign_keys(key) {
                    if inside(&child) {
                        continue;
                    }
                    let o = Outside {
                        kind: "constraint",
                        shown: alloc::format!("{con} on table {}", display_key(&child)),
                        on: root.clone(),
                        removal: Removal::ForeignKey(child.clone(), con.clone()),
                    };
                    add(o, alloc::format!("{child}\0{con}"));
                }
            }
        }
        out
    }

    /// What outside the schema uses its type `ty`, which a line names as
    /// `root`: another relation's column, another composite's field, a
    /// function whose signature or body names it.
    fn type_outside(
        &self,
        ty: &str,
        root: &(&'static str, String),
        inside: &dyn Fn(&str) -> bool,
        bodies: &BodyIndex,
        add: &mut dyn FnMut(Outside, String),
    ) {
        for u in self.active_catalog().type_uses(ty) {
            let (kind, shown, id, removal) = match u {
                TypeUse::Column { table, column } if !inside(&table) => {
                    let col = alloc::format!("{column} of table {}", display_key(&table));
                    for (vkind, view) in self.views_reading(&table, &column) {
                        let o = Outside {
                            kind: vkind,
                            shown: display_key(&view),
                            on: ("column", col.clone()),
                            removal: Removal::Relation(view.clone()),
                        };
                        add(o, view);
                    }
                    let id = alloc::format!("{table}\0{column}");
                    ("column", col, id, Removal::Column(table, column))
                }
                TypeUse::Field { composite, field } if !inside(&composite) => {
                    let shown =
                        alloc::format!("{field} of composite type {}", display_key(&composite));
                    let id = alloc::format!("{composite}\0{field}");
                    ("column", shown, id, Removal::Field(composite, field))
                }
                _ => continue,
            };
            let on = root.clone();
            add(
                Outside {
                    kind,
                    shown,
                    on,
                    removal,
                },
                id,
            );
        }
        for (f, array) in self.functions_of_type(ty, bodies) {
            if inside(&f) {
                continue;
            }
            let def = &self.active_catalog().functions()[&f];
            let shown = super::body_collations::routine_shown(self.active_catalog(), def);
            let (kind, shown) = shown.split_once(' ').expect("a kind, then the routine");
            let kind = if kind == "procedure" {
                "procedure"
            } else {
                "function"
            };
            let on = if array {
                ("type", alloc::format!("{}[]", root.1))
            } else {
                root.clone()
            };
            let shown = String::from(shown);
            let removal = Removal::Function(f.clone());
            add(
                Outside {
                    kind,
                    shown,
                    on,
                    removal,
                },
                f,
            );
        }
    }

    /// Take what [`Self::outside_dependents`] found: views deepest first,
    /// then the constraints and columns, saying nothing (the caller has
    /// listed them).
    pub(super) fn drop_outside(&mut self, deps: &[(usize, Outside)]) -> Result<(), EngineError> {
        for (_, o) in deps.iter().rev() {
            if let Removal::Relation(key) = &o.removal {
                if o.kind == "materialized view" {
                    self.exec_drop_materialized_view(core::slice::from_ref(key), true)?;
                } else {
                    self.drop_relation_key(key);
                }
            }
        }
        for (_, o) in deps {
            match &o.removal {
                Removal::ForeignKey(table, con) => {
                    self.remove_foreign_keys(&[(table.clone(), con.clone())]);
                }
                Removal::Column(table, column) => {
                    self.drop_columns(alloc::vec![(table.clone(), column.clone())])?;
                }
                Removal::Field(composite, field) => {
                    self.active_catalog_mut()
                        .drop_composite_field(composite, field);
                }
                Removal::Default(table, column) => {
                    self.alter_column_drop_default(table, column.clone())?;
                }
                Removal::Function(key) => {
                    self.active_catalog_mut().drop_function_by_key(key);
                }
                Removal::Trigger(name, table) => {
                    self.active_catalog_mut().drop_trigger(name, table);
                }
                Removal::Relation(_) => {}
            }
        }
        Ok(())
    }

    /// The functions whose signature names the row type of relation `key`:
    /// each one's key, and its name as a message shows it.
    fn functions_using_row_type(&self, key: &str) -> Vec<(String, String)> {
        let names = |t: &str| {
            let t = t.trim();
            let t = t.strip_prefix("SETOF ").unwrap_or(t).trim_end_matches("[]");
            spg_sql::namespace::key_from_text(t) == key
        };
        (self.active_catalog().functions().iter())
            .filter(|(_, f)| {
                let args = crate::system_catalog::canonical_arg_types(&f.args_repr);
                names(&f.returns) || args.split(',').any(names)
            })
            .map(|(fkey, f)| {
                let args = crate::system_catalog::canonical_arg_types(&f.args_repr);
                (
                    fkey.clone(),
                    alloc::format!("{}({args})", display_key(&f.name)),
                )
            })
            .collect()
    }

    /// The functions whose signature names user type `ty`, or whose body
    /// holds a value of it, the first made first: each one's key, and
    /// whether it is the type's array they use.
    fn functions_of_type(&self, ty: &str, bodies: &BodyIndex) -> Vec<(String, bool)> {
        let cat = self.active_catalog();
        let mut out = cat.functions_using_type(ty);
        for (f, array) in self.routines_using_type(ty, bodies) {
            if !out.iter().any(|(g, _)| *g == f) {
                out.push((f, array));
            }
        }
        out.sort_by_key(|(k, _)| cat.oid_of(spg_storage::OidClass::Function, k));
        out
    }

    /// The columns whose default draws from sequence `seq`.
    fn columns_defaulting_to(&self, seq: &str) -> Vec<(String, String)> {
        let cat = self.active_catalog();
        let mut out = Vec::new();
        for key in cat.table_names() {
            let Some(t) = cat.get(&key) else { continue };
            for c in &t.schema().columns {
                let target = (c.default_text.as_deref())
                    .and_then(|d| crate::sequence::names::default_sequence(cat, d, &key));
                if target.as_deref() == Some(seq) {
                    out.push((key.clone(), c.name.clone()));
                }
            }
        }
        out
    }

    pub(super) fn relation_kind(&self, key: &str) -> &'static str {
        if self.active_catalog().materialized_views().contains_key(key) {
            "materialized view"
        } else if self.active_catalog().views_all().contains_key(key) {
            "view"
        } else {
            "table"
        }
    }

    /// The views and materialized views whose body calls function `fkey`.
    pub(crate) fn views_calling_function(&self, fkey: &str) -> Vec<String> {
        let cat = self.active_catalog();
        let views = cat.views_all().iter().map(|(k, d)| (k, &d.body));
        let matviews = cat.materialized_views().iter();
        let mut out = Vec::new();
        for (view, body) in views
            .chain(matviews)
            .filter(|(k, _)| cat.in_current_database(k))
        {
            let Ok(Statement::Select(sel)) = spg_sql::parser::parse_stored_statement(body) else {
                continue;
            };
            let mut hit = false;
            crate::statement_calls::each(&sel, &mut |name, args| {
                hit |= self.call_resolves_to(name, args, fkey);
            });
            if hit {
                out.push(view.clone());
            }
        }
        out.sort_by_key(|v| crate::eval::regclass_name_to_oid(cat, v));
        out
    }
}
