//! The names an `ON CONFLICT` clause writes, looked up before any index is
//! inferred: a column an inference element or the WHERE after the target
//! names is 42703 at that column, a qualifier that is not what the
//! statement calls the table is 42P01 at it, and a constraint ON
//! CONSTRAINT names is 42704 (matches PG18 behavior).

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{Expr, OnConflictClause};
use spg_storage::TableSchema;

use crate::EngineError;
use crate::eval::EvalError;

/// No index or constraint answers the target (42P10, as PG18 words it).
pub(crate) fn no_arbiter() -> EngineError {
    EngineError::Raised {
        sqlstate: "42P10".into(),
        message: String::from(
            "there is no unique or exclusion constraint matching the ON CONFLICT specification",
        ),
    }
}

/// What a qualifier in the clause names, when the statement calls the
/// table `known_as`: the table, or the table's own name hidden by an
/// alias, or nothing in scope.
enum Named {
    Target,
    Hidden,
    Nothing,
}

fn named(q: &str, known_as: &str, relname: &str) -> Named {
    let aliased = spg_sql::namespace::relname(known_as) != relname;
    if q == known_as || (!aliased && q == relname) {
        Named::Target
    } else if aliased && q == relname {
        Named::Hidden
    } else {
        Named::Nothing
    }
}

/// Refuse the first column the target's elements, then its WHERE, name
/// that `schema` does not have, or name through a qualifier that is not
/// `known_as`, what the statement calls the table.
pub(crate) fn refuse_missing_columns(
    schema: &TableSchema,
    known_as: &str,
    clause: &OnConflictClause,
) -> Result<(), EngineError> {
    let exprs = (clause.target.iter().map(|t| &t.expr)).chain(&clause.index_where);
    let relname = spg_sql::namespace::relname(&schema.name);
    for e in exprs {
        let mut refs = Vec::new();
        crate::select::collect_plain_column_refs(e, &mut refs);
        for c in refs.into_iter().filter(|c| !c.name.is_empty()) {
            let exists = schema.columns.iter().any(|col| col.name == c.name);
            let Some(q) = c.qualifier else {
                if exists {
                    continue;
                }
                return Err(EngineError::Eval(EvalError::ColumnNotFound {
                    name: c.name,
                    token: c.token,
                }));
            };
            let qualifier = match named(&q, known_as, relname) {
                Named::Target if exists => continue,
                Named::Target => {
                    return Err(EngineError::Eval(EvalError::QualifiedColumnNotFound {
                        qualifier: q,
                        column: c.name,
                        token: c.token,
                    }));
                }
                Named::Hidden => {
                    let mark = crate::implicit_alias::ALIASED_REFERENCE;
                    alloc::format!("{mark}{q}{mark}{known_as}")
                }
                // a schema-qualified reference is left to the inference
                Named::Nothing if q.contains('.') => continue,
                Named::Nothing => q,
            };
            return Err(EngineError::Eval(EvalError::UnknownQualifier {
                qualifier,
                column: c.name,
                token: c.token,
            }));
        }
    }
    Ok(())
}

/// `clause` with the qualifier dropped from each column its target and
/// WHERE name through what the statement calls the table, so `(a.id)`
/// infers the index `(id)` does; `None` when none is qualified so.
pub(crate) fn unqualified(
    clause: &OnConflictClause,
    known_as: &str,
    table_key: &str,
) -> Option<OnConflictClause> {
    let relname = spg_sql::namespace::relname(table_key);
    let exprs = (clause.target.iter().map(|t| &t.expr)).chain(&clause.index_where);
    let qualified = exprs.into_iter().any(|e| {
        let mut refs = Vec::new();
        crate::select::collect_plain_column_refs(e, &mut refs);
        refs.iter().any(|c| c.qualifier.is_some())
    });
    if !qualified {
        return None;
    }
    let mut out = clause.clone();
    let mut changed = false;
    let mut strip = |e: &mut Expr| {
        let _ = e.for_each_node_mut::<()>(
            &mut |n| {
                if let Expr::Column(c) = n
                    && let Some(q) = &c.qualifier
                    && matches!(named(q, known_as, relname), Named::Target)
                {
                    c.qualifier = None;
                    changed = true;
                }
                Ok(())
            },
            &mut |_| Ok(()),
        );
    };
    for t in &mut out.target {
        strip(&mut t.expr);
    }
    if let Some(w) = &mut out.index_where {
        strip(w);
    }
    changed.then_some(out)
}

/// 42704 for a constraint `ON CONSTRAINT` names that the table lacks.
pub(crate) fn missing_constraint(name: &str, table_key: &str) -> EngineError {
    let table: String = spg_sql::namespace::relname(table_key).into();
    EngineError::Unsupported(alloc::format!(
        "constraint \"{name}\" for table \"{table}\" does not exist"
    ))
}
