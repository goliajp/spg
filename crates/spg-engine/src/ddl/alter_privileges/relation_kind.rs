//! `ALTER {VIEW | MATERIALIZED VIEW | SEQUENCE}` reaches only a relation of
//! that kind: another kind is refused (42809) even under `IF EXISTS`, as
//! on PostgreSQL 18.6, while `ALTER TABLE` renames, re-owns and moves any
//! of them.

use alloc::boxed::Box;
use alloc::format;
use core::ops::ControlFlow;

use spg_sql::ast::{AlterObjectKind as K, AlterTableStatement, AlterTableTarget, Statement};
use spg_sql::namespace::bare_of;

use crate::{Engine, EngineError, QueryResult};

/// The relation an `ALTER {VIEW | MATERIALIZED VIEW | SEQUENCE}` written
/// without `IF EXISTS` names, which must be there.
pub(crate) fn required(stmt: &Statement) -> Option<&str> {
    match stmt {
        Statement::AlterObjectRename {
            kind,
            name,
            if_exists: false,
            ..
        }
        | Statement::AlterObjectOther {
            kind,
            name,
            if_exists: false,
            ..
        }
        | Statement::AlterObjectOwner {
            kind,
            name,
            if_exists: false,
            ..
        } if matches!(kind, K::View | K::MaterializedView | K::Sequence) => Some(name),
        _ => None,
    }
}

impl Engine {
    /// `stmt` checked for the kind of relation it names; `Break` when
    /// `IF EXISTS` skips a missing one. `ALTER TABLE` on a view, a
    /// materialized view or a sequence comes back as that object's form,
    /// and an INSERT or UPDATE through a view with the view's defaults.
    pub(crate) fn relation_kind_gate(
        &mut self,
        mut stmt: Statement,
    ) -> Result<ControlFlow<QueryResult, Statement>, EngineError> {
        self.acl_require_written_usage(&stmt)?;
        if let ControlFlow::Break(done) = self.system_relation_gate(&mut stmt)? {
            return Ok(ControlFlow::Break(done));
        }
        self.drop_kind_gate(&stmt)?;
        self.with_view_defaults(&mut stmt)?;
        let (kind, name, if_exists) = match &stmt {
            Statement::AlterObjectRename {
                kind,
                name,
                if_exists,
                ..
            }
            | Statement::AlterObjectOwner {
                kind,
                name,
                if_exists,
                ..
            }
            | Statement::AlterObjectOther {
                kind,
                name,
                if_exists,
                ..
            }
            | Statement::AlterObjectSetSchema {
                kind,
                name,
                if_exists,
                ..
            } => (*kind, name, *if_exists),
            Statement::AlterViewOptions(a) => (K::View, &a.name, a.if_exists),
            Statement::AlterTable(a) if a.view => (K::View, &a.name, a.if_exists),
            Statement::AlterSequence(s) => (K::Sequence, &s.name, s.if_exists),
            Statement::AlterTable(a) => {
                let object = self.alter_table_as_object(a);
                return Ok(ControlFlow::Continue(object.unwrap_or(stmt)));
            }
            _ => return Ok(ControlFlow::Continue(stmt)),
        };
        let want = match kind {
            K::View => "view",
            K::MaterializedView => "materialized view",
            K::Sequence => "sequence",
            _ => return Ok(ControlFlow::Continue(stmt)),
        };
        let name = name.clone();
        if kind == K::Sequence {
            self.ensure_implicit_sequence(&name);
        }
        let Some(found) = self.kind_reached(&name) else {
            if if_exists {
                return Ok(ControlFlow::Break(self.alter_target_missing(&name)));
            }
            return Ok(ControlFlow::Continue(stmt));
        };
        if found == want {
            return Ok(ControlFlow::Continue(stmt));
        }
        // the owner is settled before the kind
        self.require_owner_of_reached(found, &name)?;
        let shown = bare_of(&name);
        // a sequence's options open the relation first
        if matches!(&stmt, Statement::AlterSequence(s) if s.rename_to.is_none()) {
            return Err(EngineError::Hinted {
                hint: format!("DETAIL:  This operation is not supported for {found}s."),
                inner: Box::new(EngineError::Raised {
                    sqlstate: "42809".into(),
                    message: format!("cannot open relation \"{shown}\""),
                }),
            });
        }
        Err(EngineError::Raised {
            sqlstate: "42809".into(),
            message: format!("\"{shown}\" is not a {want}"),
        })
    }

    fn require_owner_of_reached(&self, found: &str, name: &str) -> Result<(), EngineError> {
        let kind = match found {
            "table" => return self.acl_require_owner(name),
            "view" => K::View,
            "materialized view" => K::MaterializedView,
            _ => K::Sequence,
        };
        self.require_alter_owner(kind, name, None).map(drop)
    }

    /// What kind of relation `name` reaches, if any.
    pub(super) fn kind_reached(&self, name: &str) -> Option<&'static str> {
        let cat = self.active_catalog();
        if cat.has_view(name) {
            Some("view")
        } else if cat
            .materialized_views()
            .contains_key(&self.relation_key(name))
        {
            Some("materialized view")
        } else if cat.has_sequence(name) {
            Some("sequence")
        } else {
            cat.get(name).map(|_| "table")
        }
    }

    /// `ALTER TABLE` renaming, re-owning or moving a view, a materialized
    /// view or a sequence, as that object's own statement.
    fn alter_table_as_object(&self, a: &AlterTableStatement) -> Option<Statement> {
        let kind = match self.kind_reached(&a.name)? {
            "view" => K::View,
            "materialized view" => K::MaterializedView,
            "sequence" => K::Sequence,
            _ => return None,
        };
        let ([target], name, if_exists) = (a.targets.as_slice(), a.name.clone(), a.if_exists)
        else {
            return None;
        };
        Some(match target {
            AlterTableTarget::RenameTable { new } => Statement::AlterObjectRename {
                kind,
                name,
                args: None,
                new_name: new.clone(),
                if_exists,
            },
            AlterTableTarget::OwnerTo { role } => Statement::AlterObjectOwner {
                kind,
                name,
                args: None,
                role: role.clone(),
                if_exists,
            },
            AlterTableTarget::SetSchema(schema) => Statement::AlterObjectSetSchema {
                kind,
                name,
                args: None,
                schema: schema.clone(),
                if_exists,
            },
            _ => return None,
        })
    }

    /// `ALTER <object> … RENAME TO` / `OWNER TO`.
    pub(crate) fn exec_alter_object(
        &mut self,
        stmt: Statement,
    ) -> Result<QueryResult, EngineError> {
        match stmt {
            Statement::AlterObjectOwner {
                kind,
                name,
                args,
                role,
                ..
            } => {
                let role = self.role_named_by(&role);
                self.exec_alter_object_owner(kind, &name, args.as_deref(), &role)?;
            }
            Statement::AlterObjectRename {
                kind,
                name,
                args,
                new_name,
                ..
            } => self.exec_alter_object_rename(kind, &name, args.as_deref(), &new_name)?,
            _ => unreachable!("not a rename or a new owner"),
        }
        Ok(QueryResult::CommandOk {
            affected: 0,
            modified_catalog: self.catalog_change_is_committed(),
        })
    }
}
