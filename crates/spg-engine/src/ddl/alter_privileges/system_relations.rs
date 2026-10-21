//! 9.2.0 — a statement that names a system catalog or system view,
//! answered as on PostgreSQL 18.6. SPG makes these relations on read and
//! no user catalog holds them, so DDL naming one said it did not exist.
//! PostgreSQL refuses a superuser too (`"pg_class" is a system catalog`),
//! which the privilege gate, letting a superuser through, cannot say.

use alloc::borrow::Cow;
use alloc::boxed::Box;
use alloc::format;
use alloc::string::String;
use core::ops::ControlFlow;

use spg_sql::ast::{AlterObjectKind as K, Statement, TableLockMode};
use spg_sql::catalog_registry::{CATALOG_RELATIONS, INFORMATION_SCHEMA_RELATIONS};
use spg_sql::namespace::SEP;

use crate::{Engine, EngineError, QueryResult};

mod grants;
pub(crate) use grants::attnum;

/// A system relation a statement names.
pub(crate) struct SysRel {
    shown: &'static str,
    oid: u32,
    view: bool,
    info: bool,
    /// written with its schema, as an error repeats it
    written: bool,
}

impl SysRel {
    fn kind(&self) -> &'static str {
        if self.view { "view" } else { "table" }
    }
}

const ACCEPTED: QueryResult = QueryResult::CommandOk {
    affected: 0,
    modified_catalog: false,
};

impl Engine {
    /// The system relation `key` names once bound: `pg_catalog\0x`, a
    /// bare `x` no user relation holds, or `information_schema\0x`.
    pub(crate) fn system_relation(&self, key: &str) -> Option<SysRel> {
        let (schema, name) = key.split_once(SEP).unwrap_or(("", key));
        let rel = |shown: &'static str, oid: i64, kind: &str, info: bool| {
            matches!(kind, "r" | "v").then(|| SysRel {
                shown,
                oid: u32::try_from(oid).unwrap_or_default(),
                view: kind == "v",
                info,
                written: !schema.is_empty(),
            })
        };
        if schema == "information_schema" {
            let r = INFORMATION_SCHEMA_RELATIONS.iter().find(|r| r.0 == name)?;
            return rel(r.0, r.1, r.2, true);
        }
        let user = !key.contains(SEP)
            && (self.active_catalog().get(key).is_some()
                || self.active_catalog().view(key).is_some());
        if user || !matches!(schema, "" | "pg_catalog") {
            return None;
        }
        let r = CATALOG_RELATIONS.iter().find(|r| r.0 == name)?;
        rel(r.0, r.1, r.2, false)
    }

    /// `stmt` answered here when it names a system relation; `Continue`
    /// with what is left of it otherwise.
    pub(crate) fn system_relation_gate(
        &mut self,
        stmt: &mut Statement,
    ) -> Result<ControlFlow<QueryResult>, EngineError> {
        let su = self.is_superuser();
        let (view, grant) = (
            matches!(stmt, Statement::DropView { .. }),
            matches!(stmt, Statement::Grant(_)),
        );
        match stmt {
            Statement::DropTable { names, .. } | Statement::DropView { names, .. } => {
                // each name in turn; a superuser's system view passes every
                // check, so the next name is still looked at
                let mut passed = None;
                for r in names.iter().filter_map(|n| self.system_relation(n)) {
                    return Err(match (r.view, view) {
                        (false, true) => {
                            wrong_kind(&r, "view", Some("Use DROP TABLE to remove a table."))
                        }
                        (true, false) => {
                            wrong_kind(&r, "table", Some("Use DROP VIEW to remove a view."))
                        }
                        _ if !su => not_owner(r.kind(), r.shown),
                        (false, _) => system_catalog(r.shown),
                        (true, _) => {
                            passed.get_or_insert(r.shown);
                            continue;
                        }
                    });
                }
                if let Some(shown) = passed {
                    return Err(unsupported(shown));
                }
            }
            Statement::Truncate { tables, .. } => {
                if let Some(r) = self.first_system(tables) {
                    return Err(if r.view {
                        wrong_kind(&r, "table", None)
                    } else {
                        system_catalog(r.shown)
                    });
                }
            }
            Statement::AlterTable(s) => {
                if let Some(r) = self.system_relation(&s.name) {
                    let refused = s
                        .targets
                        .iter()
                        .find_map(crate::view_columns::defaults::refused_on_views);
                    return Err(self.alter_answer(&r, refused));
                }
            }
            Statement::AlterObjectRename {
                kind: K::View,
                name,
                ..
            }
            | Statement::AlterObjectOwner {
                kind: K::View,
                name,
                ..
            }
            | Statement::AlterObjectOther {
                kind: K::View,
                name,
                ..
            }
            | Statement::AlterObjectSetSchema {
                kind: K::View,
                name,
                ..
            } => {
                if let Some(r) = self.system_relation(name) {
                    return Err(self.alter_answer(&r, None));
                }
            }
            Statement::CreateIndex(s) => {
                if let Some(r) = self.system_relation(&s.table) {
                    return Err(match (r.view, su) {
                        (_, false) => not_owner(r.kind(), r.shown),
                        (false, true) => system_catalog(r.shown),
                        (true, true) => not_for_views(format!(
                            "cannot create index on relation \"{}\"",
                            r.shown
                        )),
                    });
                }
            }
            Statement::CreateTrigger(s) => {
                if let Some(r) = self.system_relation(&s.table) {
                    return Err(match (r.view, su) {
                        (false, _) => system_catalog(r.shown),
                        (true, false) => denied("view", r.shown),
                        (true, true) => unsupported(r.shown),
                    });
                }
            }
            Statement::CommentOn {
                kind,
                name,
                comment,
                ..
            } => {
                return self.comment_answer(kind, name, comment.as_deref());
            }
            Statement::Vacuum { table: Some(t), .. } => {
                self.require_no_transaction_block("VACUUM")?;
                if let Some(r) = self.system_relation(t) {
                    self.maintain_answer(&r, "vacuum");
                    return Ok(ControlFlow::Break(ACCEPTED));
                }
            }
            Statement::Analyze(Some(t)) => {
                if let Some(r) = self.system_relation(t) {
                    self.maintain_answer(&r, "analyze");
                    return Ok(ControlFlow::Break(ACCEPTED));
                }
            }
            Statement::LockTable { names, mode, .. } if self.in_transaction_block() => {
                let mode = *mode;
                return self.keep_user_relations(names, |_, r| {
                    let reads = mode == TableLockMode::AccessShare && public_reads(r);
                    if su || reads {
                        Ok(())
                    } else {
                        Err(denied(r.kind(), r.shown))
                    }
                });
            }
            Statement::Grant(g) | Statement::Revoke(g) => {
                return self.grant_answer(g, grant, su);
            }
            _ => {}
        }
        self.create_in_catalog(stmt, su)?;
        Ok(ControlFlow::Continue(()))
    }

    fn first_system(&self, names: &[String]) -> Option<SysRel> {
        names.iter().find_map(|n| self.system_relation(n))
    }

    fn in_transaction_block(&self) -> bool {
        self.sess().routine_depth > 0 || self.current_tx.is_some_and(|tx| self.is_tx_open(tx))
    }

    /// `ALTER TABLE` or `ALTER VIEW` on a system relation; `refused` names
    /// the subcommand a view cannot take.
    fn alter_answer(&self, r: &SysRel, refused: Option<&str>) -> EngineError {
        match (r.view, refused) {
            _ if !self.is_superuser() => not_owner(r.kind(), r.shown),
            (false, _) => system_catalog(r.shown),
            (true, Some(action)) => not_for_views(format!(
                "ALTER action {action} cannot be performed on relation \"{}\"",
                r.shown
            )),
            (true, None) => unsupported(r.shown),
        }
    }

    fn maintain_answer(&mut self, r: &SysRel, verb: &str) {
        if !self.is_superuser() {
            self.warning(format!(
                "permission denied to {verb} \"{}\", skipping it",
                r.shown
            ));
        } else if r.view {
            self.warning(format!(
                "skipping \"{}\" --- cannot {verb} non-tables or special system tables",
                r.shown
            ));
        }
    }

    /// `names` without its system relations, each first passed by `check`;
    /// done when none is left.
    fn keep_user_relations(
        &mut self,
        names: &mut alloc::vec::Vec<String>,
        mut check: impl FnMut(&mut Self, &SysRel) -> Result<(), EngineError>,
    ) -> Result<ControlFlow<QueryResult>, EngineError> {
        let mut kept = alloc::vec::Vec::with_capacity(names.len());
        for n in names.drain(..) {
            match self.system_relation(&n) {
                Some(r) => check(self, &r)?,
                None => kept.push(n),
            }
        }
        *names = kept;
        Ok(if names.is_empty() {
            ControlFlow::Break(ACCEPTED)
        } else {
            ControlFlow::Continue(())
        })
    }

    /// A relation made in `pg_catalog`, which only the bootstrap may.
    fn create_in_catalog(&self, stmt: &Statement, su: bool) -> Result<(), EngineError> {
        let name = match stmt {
            Statement::CreateTable(s) => &s.name,
            Statement::CreateView(s) => &s.name,
            Statement::CreateSequence(s) => &s.name,
            Statement::CreateMaterializedView(s) => &s.name,
            // a composite type is a relation too
            Statement::CreateType(s)
                if matches!(s.kind, spg_sql::ast::TypeKind::Composite { .. }) =>
            {
                &s.name
            }
            _ => return Ok(()),
        };
        match name.strip_prefix("pg_catalog\0") {
            Some(bare) if su => Err(EngineError::Hinted {
                hint: String::from(
                    "DETAIL:  System catalog modifications are currently disallowed.",
                ),
                inner: Box::new(EngineError::Raised {
                    sqlstate: Cow::Borrowed("42501"),
                    message: format!("permission denied to create \"pg_catalog.{bare}\""),
                }),
            }),
            _ => Ok(()),
        }
    }
}

/// Whether PUBLIC may read `r`, so a role holds its SELECT.
fn public_reads(r: &SysRel) -> bool {
    crate::catalog_acl::public_reads(r.shown, r.info)
}

fn system_catalog(shown: &str) -> EngineError {
    EngineError::Raised {
        sqlstate: Cow::Borrowed("42501"),
        message: format!("permission denied: \"{shown}\" is a system catalog"),
    }
}

fn not_owner(kind: &str, shown: &str) -> EngineError {
    EngineError::Unsupported(format!("must be owner of {kind} {shown}"))
}

fn denied(kind: &str, shown: &str) -> EngineError {
    EngineError::Unsupported(format!("permission denied for {kind} {shown}"))
}

fn wrong_kind(r: &SysRel, what: &str, hint: Option<&str>) -> EngineError {
    let inner = EngineError::Raised {
        sqlstate: Cow::Borrowed("42809"),
        message: format!("\"{}\" is not a {what}", r.shown),
    };
    match hint {
        Some(h) => EngineError::Hinted {
            hint: format!("HINT:  {h}"),
            inner: Box::new(inner),
        },
        None => inner,
    }
}

fn not_for_views(message: String) -> EngineError {
    EngineError::Hinted {
        hint: String::from("DETAIL:  This operation is not supported for views."),
        inner: Box::new(EngineError::Raised {
            sqlstate: Cow::Borrowed("42809"),
            message,
        }),
    }
}

/// What PostgreSQL lets a superuser change in a system view or a system
/// relation's privileges, which SPG, making them on read, does not keep.
fn unsupported(shown: &str) -> EngineError {
    EngineError::Raised {
        sqlstate: Cow::Borrowed("0A000"),
        message: format!("changing the system relation \"{shown}\" is not supported"),
    }
}
