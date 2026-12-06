//! v7.37.16 (16.12) — catalog walks for partition introspection
//! functions (`pg_partition_root`, `pg_partition_ancestors`).
//!
//! Lives in its own module so the eval-layer builtins can call
//! it without depending on the engine-private `partition.rs`
//! helpers (which take an `&Catalog` but are scoped to engine
//! internals + tests).

use alloc::string::{String, ToString};
use alloc::vec::Vec;

use spg_storage::{Catalog, PartitionRole, Value};

use crate::eval::EvalError;
use crate::partition::keyed;

/// Return the top-most partition ancestor of the table keyed `name`, as its regclass prints it. For a
/// non-partition table, returns `Some(name.to_string())` — callers
/// that need PG's `pg_partition_root` NULL-for-plain-tables rule
/// (round 770: PG answers NULL there, the old note here claimed
/// otherwise) must gate on `partition_role` themselves.
/// Returns `None` only when `name` isn't in the catalog at all.
#[must_use]
pub fn root_of(catalog: &Catalog, name: &str) -> Option<Value<'static>> {
    root_key(catalog, name).map(|k| regclass(catalog, &k))
}

/// The catalog key of [`root_of`].
pub(crate) fn root_key(catalog: &Catalog, name: &str) -> Option<String> {
    let mut cur: String = name.to_string();
    let mut seen_depth: u32 = 0;
    // Bounded loop guards against catalog cycles (none should
    // exist — DDL gates reject them — but defensive).
    while seen_depth < 256 {
        let t = keyed(catalog, &cur)?;
        match &t.schema().partition_role {
            // Walk up via the partition's recorded parent_name.
            Some(PartitionRole::Range { parent_name, .. })
            | Some(PartitionRole::List { parent_name, .. })
            | Some(PartitionRole::Hash { parent_name, .. })
            | Some(PartitionRole::Default { parent_name }) => {
                cur = parent_name.clone();
            }
            // Parent of a partition tree, or a plain non-partition
            // table — either way, this is the root.
            _ => return Some(cur),
        }
        seen_depth += 1;
    }
    Some(cur)
}

/// Return the leaf → root chain of partition ancestors of the table keyed
/// `name`. The first element is `name`; the last is the root.
/// Empty when `name` isn't in the catalog.
#[must_use]
pub fn ancestors_of(catalog: &Catalog, name: &str) -> Vec<Value<'static>> {
    let mut out: Vec<Value<'static>> = Vec::new();
    let mut cur: String = name.to_string();
    let mut seen_depth: u32 = 0;
    while seen_depth < 256 {
        let Some(t) = keyed(catalog, &cur) else {
            return Vec::new();
        };
        out.push(regclass(catalog, &cur));
        match &t.schema().partition_role {
            Some(PartitionRole::Range { parent_name, .. })
            | Some(PartitionRole::List { parent_name, .. })
            | Some(PartitionRole::Hash { parent_name, .. })
            | Some(PartitionRole::Default { parent_name }) => {
                cur = parent_name.clone();
            }
            _ => return out,
        }
        seen_depth += 1;
    }
    out
}

/// v7.39 (read01 partitionfuncs.c) — the `pg_partition_tree(name)` row
/// set: `(relid, parentrelid, isleaf, level)`, BFS from `name` (levels
/// relative to it). `parentrelid` is the relation's REAL parent even
/// when the walk starts mid-tree (PG). A relation outside any
/// partition tree — or missing — yields no rows.
#[must_use]
pub fn tree_of(
    catalog: &Catalog,
    name: &str,
) -> Vec<(Value<'static>, Option<Value<'static>>, bool, i64)> {
    let Some(t) = keyed(catalog, name) else {
        return Vec::new();
    };
    if t.schema().partition_role.is_none() {
        return Vec::new();
    }
    let parent_of = |n: &str| -> Option<String> {
        match &keyed(catalog, n)?.schema().partition_role {
            Some(
                PartitionRole::Range { parent_name, .. }
                | PartitionRole::List { parent_name, .. }
                | PartitionRole::Hash { parent_name, .. }
                | PartitionRole::Default { parent_name },
            ) => Some(parent_name.clone()),
            _ => None,
        }
    };
    let is_leaf = |n: &str| -> bool {
        keyed(catalog, n).is_none_or(|t| t.schema().partitioned_as().is_none())
    };
    let all = catalog.table_names();
    let mut out: Vec<(String, Option<String>, bool, i64)> =
        alloc::vec![(name.to_string(), parent_of(name), is_leaf(name), 0)];
    let mut frontier: Vec<String> = alloc::vec![name.to_string()];
    let mut level: i64 = 0;
    while !frontier.is_empty() && level < 256 {
        level += 1;
        let mut next: Vec<String> = Vec::new();
        for cand in &all {
            if let Some(p) = parent_of(cand) {
                if frontier.iter().any(|f| f == &p) {
                    out.push((cand.clone(), Some(p), is_leaf(cand), level));
                    next.push(cand.clone());
                }
            }
        }
        frontier = next;
    }
    let shown = |k: &str| regclass(catalog, k);
    out.into_iter()
        .map(|(relid, parent, leaf, level)| (shown(&relid), parent.map(|p| shown(&p)), leaf, level))
        .collect()
}

fn text_arg<'v>(f: &str, v: &'v Value<'_>) -> Result<Option<&'v str>, EvalError> {
    match v {
        Value::Text(s) => Ok(Some(s)),
        Value::Null => Ok(None),
        other => Err(EvalError::TypeMismatch {
            detail: alloc::format!(
                "{f}() arg must be TEXT, got {}",
                crate::conversions::pg_type_name_for_error_opt(other.data_type())
            ),
        }),
    }
}

/// `pg_partition_root(regclass)`: the top-most ancestor of a partition (a
/// parent is its own root), NULL for a plain table or an unresolved OID.
pub(crate) fn pg_partition_root(
    cat: Option<&Catalog>,
    arg: &Value<'_>,
) -> Result<Value<'static>, EvalError> {
    let Some(cat) = cat else {
        return Ok(Value::Null);
    };
    let key = match arg {
        Value::RegClass(oid, _) => crate::system_catalog::relation_key_for_oid(cat, *oid),
        Value::SmallInt(oid) => crate::system_catalog::relation_key_for_oid(cat, i64::from(*oid)),
        Value::Int(oid) => crate::system_catalog::relation_key_for_oid(cat, i64::from(*oid)),
        Value::BigInt(oid) => crate::system_catalog::relation_key_for_oid(cat, *oid),
        other => text_arg("pg_partition_root", other)?
            .and_then(|text| crate::bind_names::key_of_text(cat, text)),
    };
    Ok(key
        .filter(|key| keyed(cat, key).is_some_and(|t| t.schema().partition_role.is_some()))
        .and_then(|key| root_of(cat, &key))
        .unwrap_or(Value::Null))
}

/// `pg_partition_ancestors(regclass)` as a scalar: the chain, leaf to root,
/// with commas. The set-returning form is the table function's.
pub(crate) fn pg_partition_ancestors(
    cat: Option<&Catalog>,
    arg: &Value<'_>,
) -> Result<Value<'static>, EvalError> {
    let (Some(text), Some(cat)) = (text_arg("pg_partition_ancestors", arg)?, cat) else {
        return Ok(Value::Null);
    };
    let chain: Vec<String> = crate::bind_names::key_of_text(cat, text)
        .map(|key| ancestors_of(cat, &key))
        .unwrap_or_default()
        .iter()
        .map(crate::eval::value_to_text)
        .collect();
    Ok(if chain.is_empty() {
        Value::Null
    } else {
        Value::text::<String>(chain.join(","))
    })
}

/// A relation `key` names as its regclass prints it.
pub(crate) fn shown(catalog: &Catalog, key: &str) -> String {
    match regclass(catalog, key) {
        Value::RegClass(_, name) => name.into(),
        _ => key.to_string(),
    }
}

/// The relation `key` names as the partition functions answer it.
fn regclass(catalog: &Catalog, key: &str) -> Value<'static> {
    let Some(oid) = crate::system_catalog::relation_oid(catalog, key) else {
        return Value::Null;
    };
    let name = crate::system_catalog::relation_display_for_oid(catalog, oid);
    Value::RegClass(oid, name.unwrap_or_else(|| key.to_string()).into())
}

impl crate::Engine {
    /// The key of the relation a regclass argument names: an oid, or text
    /// read as one (`'t'`, `'1000001'`, as psql passes it); `None` for NULL
    /// or an oid naming nothing. A name of no relation is the cast's refusal.
    pub(crate) fn regclass_arg(
        &self,
        value: Option<&spg_storage::Value<'static>>,
        written: Option<&spg_sql::ast::Expr>,
        ctx: &crate::eval::EvalContext<'_>,
    ) -> Result<Option<String>, crate::EngineError> {
        use spg_storage::Value;
        let oid = match value {
            Some(Value::Int(n)) => i64::from(*n),
            Some(Value::BigInt(n) | Value::RegClass(n, _)) => *n,
            // only a literal reads digits as an oid: text is a name
            Some(Value::Text(name))
                if !matches!(
                    written,
                    Some(spg_sql::ast::Expr::Literal(spg_sql::ast::Literal::String(
                        _
                    )))
                ) =>
            {
                return match self.table_key(name) {
                    Some(key) => Ok(Some(key)),
                    None => Err(crate::EngineError::Raised {
                        sqlstate: "42P01".into(),
                        message: alloc::format!("relation \"{name}\" does not exist"),
                    }),
                };
            }
            Some(Value::Text(_)) => {
                let Some(e) = written else {
                    return Ok(None);
                };
                let cast = spg_sql::ast::Expr::Cast {
                    expr: alloc::boxed::Box::new(e.clone()),
                    target: spg_sql::ast::CastTarget::RegClass,
                };
                let row = spg_storage::Row::new(Vec::new());
                match crate::eval::eval_expr(&cast, &row, ctx).map_err(crate::EngineError::Eval)? {
                    Value::RegClass(n, _) => n,
                    _ => return Ok(None),
                }
            }
            _ => return Ok(None),
        };
        Ok(crate::system_catalog::relation_key_for_oid(
            self.active_catalog(),
            oid,
        ))
    }
}
