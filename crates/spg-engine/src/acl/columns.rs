//! `GRANT … (col, …) ON t`: privileges kept on a column of its own.

use alloc::string::{String, ToString};

use spg_storage::AclItem;

use crate::{Engine, EngineError};

impl Engine {
    /// A column-scoped GRANT / REVOKE. Column grants live in the COLUMN's
    /// own acl (PG `pg_attribute.attacl`) and never touch
    /// the table's `relacl`, which is why a role can hold `SELECT (pub)` while
    /// `has_table_privilege(…, 'SELECT')` stays false.
    pub(crate) fn acl_apply_columns(
        &mut self,
        table: &str,
        mask: u16,
        columns: &[String],
        grantees: &[String],
        grant: bool,
        grant_option: bool,
    ) -> Result<(), EngineError> {
        self.acl_require_owner(table)?;
        // whoever may grant here acts as the owner, which PostgreSQL records
        let grantor = match self.active_catalog().get(table) {
            Some(t) => self.table_owner(t.schema()).to_string(),
            None => self.current_role().to_string(),
        };
        let cat = self.active_catalog_mut();
        let t = cat.get_mut(table).ok_or_else(|| {
            EngineError::Unsupported(alloc::format!("relation \"{table}\" does not exist"))
        })?;
        for cname in columns {
            let Some(col) = t
                .schema_mut()
                .columns
                .iter_mut()
                .find(|sc| sc.name.eq_ignore_ascii_case(cname))
            else {
                continue;
            };
            for g in grantees {
                let at = col
                    .acl
                    .iter()
                    .position(|a| a.grantee.eq_ignore_ascii_case(g));
                if grant {
                    match at {
                        Some(i) => {
                            col.acl[i].privs |= mask;
                            if grant_option {
                                col.acl[i].grantable |= mask;
                            }
                        }
                        None => col.acl.push(AclItem {
                            grantee: g.clone(),
                            privs: mask,
                            grantable: if grant_option { mask } else { 0 },
                            grantor: grantor.clone(),
                        }),
                    }
                } else if let Some(i) = at {
                    if grant_option {
                        col.acl[i].grantable &= !mask;
                    } else {
                        col.acl[i].privs &= !mask;
                        col.acl[i].grantable &= !mask;
                    }
                    if col.acl[i].privs == 0 {
                        col.acl.remove(i);
                    }
                }
            }
        }
        Ok(())
    }
}
