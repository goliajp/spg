//! The schemas and the user types a dump creates before its tables, in an
//! order each one's dependencies are already there for.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::Catalog;

use super::{ddl_type, quote_ident};

/// A stored key as SQL: public's bare, any other schema's qualified.
pub(super) fn qualified(key: &str) -> String {
    let (schema, name) = spg_sql::namespace::split_key(key);
    if spg_sql::namespace::is_qualified(key) {
        format!("{}.{}", quote_ident(schema), quote_ident(name))
    } else {
        quote_ident(name)
    }
}

/// `CREATE SCHEMA` for every user schema.
pub(super) fn schemas(cat: &Catalog) -> String {
    let mut out = String::new();
    for s in cat.user_schemas() {
        out.push_str(&format!("CREATE SCHEMA {};\n", quote_ident(&s)));
    }
    out
}

/// The user types: enums, then domains and composites once what they
/// are built on has been created.
pub(super) fn types(cat: &Catalog) -> String {
    let mut out = String::new();
    let mut made: Vec<&str> = Vec::new();
    for (key, e) in cat.enum_types() {
        let labels: Vec<String> = e.labels.iter().map(|l| quote_literal(l)).collect();
        out.push_str(&format!(
            "CREATE TYPE {} AS ENUM ({});\n",
            qualified(key),
            labels.join(", ")
        ));
        made.push(key);
    }
    let mut pending: Vec<&str> = cat
        .domain_types()
        .keys()
        .chain(cat.composite_types().keys())
        .map(String::as_str)
        .collect();
    while !pending.is_empty() {
        let before = pending.len();
        pending.retain(|key| {
            let deps = depends_on(cat, key);
            if !deps.iter().all(|d| made.contains(d)) {
                return true;
            }
            out.push_str(&create(cat, key));
            made.push(key);
            false
        });
        // a cycle cannot be created; stop rather than loop
        if pending.len() == before {
            break;
        }
    }
    out
}

fn depends_on<'c>(cat: &'c Catalog, key: &str) -> Vec<&'c str> {
    if let Some(d) = cat.domain_types().get(key) {
        return d.base_domain.as_deref().into_iter().collect();
    }
    cat.composite_types()
        .get(key)
        .map(|c| {
            c.field_user_types
                .iter()
                .flatten()
                .map(String::as_str)
                .collect()
        })
        .unwrap_or_default()
}

fn create(cat: &Catalog, key: &str) -> String {
    if let Some(d) = cat.domain_types().get(key) {
        let base = d
            .base_domain
            .as_deref()
            .map_or_else(|| ddl_type(d.base_type), qualified);
        let mut s = format!("CREATE DOMAIN {} AS {base}", qualified(key));
        if let Some(def) = &d.default {
            s.push_str(&format!(" DEFAULT {def}"));
        }
        if !d.nullable {
            s.push_str(" NOT NULL");
        }
        for c in &d.checks {
            s.push_str(&format!(
                " CONSTRAINT {} CHECK ({})",
                quote_ident(&c.name),
                c.expr
            ));
        }
        return s + ";\n";
    }
    let Some(c) = cat.composite_types().get(key) else {
        return String::new();
    };
    let fields: Vec<String> = c
        .fields
        .iter()
        .enumerate()
        .map(|(i, (name, ty))| {
            let ty = match c.field_user_types.get(i).and_then(Option::as_deref) {
                Some(u) => qualified(u),
                None => ddl_type(*ty),
            };
            format!("{} {ty}", quote_ident(name))
        })
        .collect();
    format!(
        "CREATE TYPE {} AS ({});\n",
        qualified(key),
        fields.join(", ")
    )
}

fn quote_literal(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}
