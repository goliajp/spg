//! `pg_hba_file_rules`: the host-based authentication rules the host read
//! from its file, one row a rule. A host without such a file, an embedded
//! database among them, has none.

use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::{ColumnSchema, Row, Value};

/// One rule of the host's authentication file, as `pg_hba_file_rules`
/// shows it.
#[derive(Debug, Clone, Default)]
pub struct HbaRule {
    pub line_number: i32,
    /// `local`, `host`, `hostssl` or `hostnossl`.
    pub conn_type: String,
    pub databases: Vec<String>,
    pub users: Vec<String>,
    /// The address, or `all`; `None` for a `local` rule.
    pub address: Option<String>,
    pub netmask: Option<String>,
    pub auth_method: String,
}

/// The file the host read its rules from, and the rules in order.
#[derive(Debug, Clone, Default)]
pub struct HbaFile {
    pub file_name: String,
    pub rules: Vec<HbaRule>,
}

/// PostgreSQL 18's columns, the ones its empty catalog listed.
pub(crate) fn columns() -> Vec<ColumnSchema> {
    crate::system_catalog::synth_empty_pg_catalog("__spg_pg_hba_file_rules")
        .map(|(cols, _)| cols)
        .unwrap_or_default()
}

pub(crate) fn rows() -> Vec<Row<'static>> {
    let Some(file) = crate::host::hba() else {
        return Vec::new();
    };
    let text = |s: &Option<String>| s.as_ref().map_or(Value::Null, |s| Value::text(s.clone()));
    let list = |v: &[String]| Value::TextArray(v.iter().cloned().map(Some).collect());
    (1..)
        .zip(&file.rules)
        .map(|(n, r)| {
            Row::new(alloc::vec![
                Value::Int(n),
                Value::text(file.file_name.clone()),
                Value::Int(r.line_number),
                Value::text(r.conn_type.clone()),
                list(&r.databases),
                list(&r.users),
                text(&r.address),
                text(&r.netmask),
                Value::text(r.auth_method.clone()),
                Value::Null,
                Value::Null,
            ])
        })
        .collect()
}
