//! A system relation's comments and privileges: a superuser's comment is
//! kept by the relation's oid, and a GRANT or REVOKE by anyone else
//! changes nothing and says so.

use alloc::borrow::Cow;
use alloc::format;
use alloc::string::String;
use core::ops::ControlFlow;

use spg_sql::ast::{GrantObject, GrantStatement};
use spg_sql::catalog_registry::{CATALOG_RELATIONS, INFORMATION_SCHEMA_RELATIONS};
use spg_storage::{CommentTarget, PG_CLASS};

use super::{SysRel, denied, not_owner, public_reads, unsupported, wrong_kind};
use crate::{Engine, EngineError, QueryResult};

impl Engine {
    /// GRANT or REVOKE by a role that holds a system relation's SELECT
    /// only through PUBLIC, without the grant option: nothing changes, and
    /// a WARNING says so for the relation or each column it names.
    pub(super) fn grant_answer(
        &mut self,
        g: &mut GrantStatement,
        grant: bool,
        su: bool,
    ) -> Result<ControlFlow<QueryResult>, EngineError> {
        let GrantObject::Tables(names) = &mut g.object else {
            return Ok(ControlFlow::Continue(()));
        };
        let columns: alloc::vec::Vec<String> = g
            .privileges
            .iter()
            .flat_map(|p| p.columns.iter().cloned())
            .collect();
        let verdict = if grant {
            "no privileges were granted"
        } else {
            "no privileges could be revoked"
        };
        self.keep_user_relations(names, |e, r| {
            if su {
                return Err(unsupported(r.shown));
            }
            if !public_reads(r) {
                return Err(denied(r.kind(), r.shown));
            }
            if !columns.is_empty() {
                for c in &columns {
                    e.warning(format!(
                        "{verdict} for column \"{c}\" of relation \"{}\"",
                        r.shown
                    ));
                }
                return Ok(());
            }
            e.warning(format!("{verdict} for \"{}\"", r.shown));
            if !grant {
                let own = e.system_relation_columns(r);
                e.warn_system_relation_columns(r.shown, !r.view, &own);
            }
            Ok(())
        })
    }

    fn system_relation_columns(&self, r: &SysRel) -> alloc::vec::Vec<String> {
        let cols = if r.info {
            crate::info_schema::info_schema_columns(r.shown)
        } else {
            crate::system_catalog::catalog_relation_columns(r.shown, self.active_catalog())
        };
        cols.unwrap_or_default()
            .into_iter()
            .map(|c| c.name)
            .collect()
    }

    /// `COMMENT ON {TABLE | VIEW | COLUMN}` naming a system relation: a
    /// superuser's comment is kept by the relation's oid.
    pub(super) fn comment_answer(
        &mut self,
        kind: &str,
        name: &str,
        comment: Option<&str>,
    ) -> Result<ControlFlow<QueryResult>, EngineError> {
        let (relation, column) = match kind {
            "column" => match name.rsplit_once('.') {
                Some((t, c)) => (t, Some(c)),
                None => return Ok(ControlFlow::Continue(())),
            },
            "table" | "view" => (name, None),
            _ => return Ok(ControlFlow::Continue(())),
        };
        let Some(r) = self.system_relation(relation) else {
            return Ok(ControlFlow::Continue(()));
        };
        match (kind, r.view) {
            ("table", true) => return Err(wrong_kind(&r, "table", None)),
            ("view", false) => return Err(wrong_kind(&r, "view", None)),
            _ => {}
        }
        if let Some(c) = column
            && !self.system_relation_columns(&r).iter().any(|n| n == c)
        {
            let shown = match (r.written, r.info) {
                (false, _) => Cow::Borrowed(r.shown),
                (true, true) => Cow::Owned(format!("information_schema.{}", r.shown)),
                (true, false) => Cow::Owned(format!("pg_catalog.{}", r.shown)),
            };
            return Err(EngineError::Raised {
                sqlstate: Cow::Borrowed("42703"),
                message: format!("column \"{c}\" of relation \"{shown}\" does not exist"),
            });
        }
        if !self.is_superuser() {
            let what = if column.is_some() {
                "relation"
            } else {
                r.kind()
            };
            return Err(not_owner(what, r.shown));
        }
        let target = match column {
            Some(c) => CommentTarget::Column {
                table: r.oid,
                column: String::from(c),
            },
            None => CommentTarget::Object {
                class: PG_CLASS,
                oid: r.oid,
            },
        };
        let comment = comment.filter(|c| !c.is_empty());
        self.active_catalog_mut().set_comment(target, comment);
        Ok(ControlFlow::Break(QueryResult::CommandOk {
            affected: 0,
            modified_catalog: self.catalog_change_is_committed(),
        }))
    }
}

/// The column number of `column` in the system relation numbered `oid`.
pub(crate) fn attnum(cat: &spg_storage::Catalog, oid: u32, column: &str) -> Option<i32> {
    let oid = i64::from(oid);
    let cols = match CATALOG_RELATIONS.iter().find(|r| r.1 == oid) {
        Some(r) => crate::system_catalog::catalog_relation_columns(r.0, cat),
        None => {
            let r = INFORMATION_SCHEMA_RELATIONS.iter().find(|r| r.1 == oid)?;
            crate::info_schema::info_schema_columns(r.0)
        }
    }?;
    let at = cols.iter().position(|c| c.name == column)?;
    i32::try_from(at + 1).ok()
}
