//! A table's privileges reach its columns. A REVOKE on the table takes the
//! same privileges from each column's own list, and a GRANT or REVOKE on
//! columns by a role that is not the owner passes on what the role may on
//! the table or on that column. PostgreSQL 18.6 warns column by column,
//! the system columns first, where the role could pass on none or not all.

use alloc::string::{String, ToString};
use alloc::vec::Vec;

use crate::acl::list::{self, TABLE};
use crate::{Engine, EngineError};

/// Set while a GRANT or REVOKE of ALL privileges runs: it warns only where
/// the role could pass on none of them.
const GRANTING_ALL_KEY: &str = "__spg_granting_all";

/// The system columns, in attribute number order.
const SYSTEM: [&str; 6] = ["tableoid", "cmax", "xmax", "cmin", "xmin", "ctid"];

/// What the current role may pass on of a table's privileges, and the
/// grantor it is recorded under.
struct Authority {
    grantor: String,
    /// `None` for the owner, who may pass on everything.
    passable: Option<(u16, Vec<u16>)>,
    /// Per column, whether the role holds any privilege on it at all.
    holds: Vec<bool>,
    names: Vec<String>,
}

impl Engine {
    pub(crate) fn granting_all(&self) -> bool {
        self.sess().session_params.contains_key(GRANTING_ALL_KEY)
    }

    /// `f`, a GRANT or REVOKE, of ALL privileges when `all`.
    pub(crate) fn while_granting<T>(
        &mut self,
        all: bool,
        f: impl FnOnce(&mut Self) -> Result<T, EngineError>,
    ) -> Result<T, EngineError> {
        if !all {
            return f(self);
        }
        let key = String::from(GRANTING_ALL_KEY);
        self.sess_mut()
            .session_params
            .insert(key.clone(), String::new());
        let out = f(self);
        self.sess_mut().session_params.remove(&key);
        out
    }

    fn column_authority(&self, table: &str) -> Result<Authority, EngineError> {
        let t = self.active_catalog().get(table).ok_or_else(|| {
            EngineError::Unsupported(alloc::format!("relation \"{table}\" does not exist"))
        })?;
        let schema = t.schema();
        let owner = self.table_owner(schema).to_string();
        let names = schema.columns.iter().map(|c| c.name.clone()).collect();
        if self.acts_as_owner(&owner) {
            let holds = alloc::vec![true; schema.columns.len()];
            return Ok(Authority {
                grantor: owner,
                passable: None,
                holds,
                names,
            });
        }
        let roles = self.effective_users().effective_roles(self.current_role());
        let on_table = schema
            .acl
            .as_deref()
            .map_or(0, |a| list::grantable(a, &roles));
        let held = list::held(schema.acl.as_deref(), TABLE, &owner, &roles);
        let columns = schema
            .columns
            .iter()
            .map(|c| on_table | list::grantable(&c.acl, &roles))
            .collect();
        let holds = schema
            .columns
            .iter()
            .map(|c| held | list::held(Some(&c.acl), TABLE, &owner, &roles) != 0)
            .collect();
        Ok(Authority {
            grantor: self.current_role().to_string(),
            passable: Some((on_table, columns)),
            holds,
            names,
        })
    }

    fn warn_column(&mut self, grant: bool, got: u16, mask: u16, column: &str, rel: &str) {
        let verdict = match (grant, got == 0) {
            _ if got == mask || (got != 0 && self.granting_all()) => return,
            (true, true) => "no privileges were granted",
            (true, false) => "not all privileges were granted",
            (false, true) => "no privileges could be revoked",
            (false, false) => "not all privileges could be revoked",
        };
        self.warning(alloc::format!(
            "{verdict} for column \"{column}\" of relation \"{rel}\""
        ));
    }

    /// After a REVOKE of `mask` on `table`: each column's list loses it too.
    pub(crate) fn revoke_table_columns(
        &mut self,
        table: &str,
        mask: u16,
        grantees: &[String],
        grant_option: bool,
        cascade: bool,
    ) -> Result<(), EngineError> {
        let auth = self.column_authority(table)?;
        let rel = spg_sql::namespace::bare_of(table);
        if let Some((on_table, _)) = &auth.passable {
            for c in SYSTEM {
                self.warn_column(false, on_table & mask, mask, c, rel);
            }
        }
        let all: Vec<usize> = (0..auth.names.len()).collect();
        self.edit_columns(
            table,
            &auth,
            &all,
            mask,
            grantees,
            false,
            grant_option,
            cascade,
        )
    }

    /// A REVOKE of a system relation by a role holding nothing to give:
    /// each column says nothing was revoked, a table's system ones first.
    pub(crate) fn warn_system_relation_columns(
        &mut self,
        rel: &str,
        table: bool,
        columns: &[String],
    ) {
        let system = if table { &SYSTEM[..] } else { &[] };
        for c in system
            .iter()
            .copied()
            .chain(columns.iter().map(String::as_str))
        {
            self.warn_column(false, 0, 1, c, rel);
        }
    }

    /// A GRANT or REVOKE of `mask` on the columns `written` of `table`.
    pub(crate) fn acl_apply_columns(
        &mut self,
        table: &str,
        mask: u16,
        written: &[String],
        grantees: &[String],
        grant: bool,
        grant_option: bool,
        cascade: bool,
    ) -> Result<(), EngineError> {
        let auth = self.column_authority(table)?;
        let rel = spg_sql::namespace::bare_of(table);
        let mut at = Vec::new();
        for w in written {
            let Some(i) = auth.names.iter().position(|n| n.eq_ignore_ascii_case(w)) else {
                continue;
            };
            if !auth.holds[i] {
                return Err(EngineError::Unsupported(alloc::format!(
                    "permission denied for column \"{}\" of relation \"{rel}\"",
                    auth.names[i]
                )));
            }
            at.push(i);
        }
        self.edit_columns(
            table,
            &auth,
            &at,
            mask,
            grantees,
            grant,
            grant_option,
            cascade,
        )
    }

    /// Each column at `at` passes on what the role may of `mask`, with a
    /// warning where that is less.
    #[allow(clippy::too_many_arguments)]
    fn edit_columns(
        &mut self,
        table: &str,
        auth: &Authority,
        at: &[usize],
        mask: u16,
        grantees: &[String],
        grant: bool,
        grant_option: bool,
        cascade: bool,
    ) -> Result<(), EngineError> {
        let rel = spg_sql::namespace::bare_of(table);
        let mut got = Vec::with_capacity(at.len());
        for &i in at {
            let g = auth.passable.as_ref().map_or(mask, |(_, c)| c[i] & mask);
            if auth.passable.is_some() {
                self.warn_column(grant, g, mask, &auth.names[i], rel);
            }
            got.push((i, g));
        }
        let t = self.active_catalog_mut().get_mut(table).ok_or_else(|| {
            EngineError::Unsupported(alloc::format!("relation \"{table}\" does not exist"))
        })?;
        let columns = &mut t.schema_mut().columns;
        for (i, g) in got.into_iter().filter(|(_, g)| *g != 0) {
            list::edit(
                &mut columns[i].acl,
                g,
                grantees,
                grant,
                grant_option,
                &auth.grantor,
                cascade,
            )?;
        }
        Ok(())
    }
}
