//! A table privilege refused to a MySQL session, in MySQL 9.7's words:
//! `SELECT command denied to user 'a'@'localhost' for table 't1'`, errno
//! 1142. It names the privilege that is missing (a JOIN refused on its
//! second table says SELECT for that table), the login with the client's
//! host, and the table without its database.
//!
//! The privilege is checked before the table's existence: a table that does
//! not exist is refused the same way, so an account cannot learn which
//! tables exist (`Table 't.nosuch' doesn't exist`, 1146, only for an
//! account that holds the privilege for the whole database).

use alloc::string::String;

use spg_sql::ast::Statement;
use spg_storage::{StorageError, priv_bits};

use crate::acl::{ColRead, column_privs, privs_of_roles};
use crate::{Engine, EngineError};

/// Set in the session a trigger's body runs in, where its definer is another account.
pub(crate) const DEFINER_KEY: &str = "spg.trigger_definer";

impl Engine {
    /// The refusal of `wanted` on the table or view `table`: PostgreSQL's
    /// sentence for its kind, or MySQL's on a MySQL session.
    pub(crate) fn relation_denied(&self, table: &str, wanted: u16) -> EngineError {
        if !self.sess().speaks_mysql {
            return if self.view_oid(table).is_some() {
                crate::view_acl::view_denied(table)
            } else {
                crate::acl::table_denied(table)
            };
        }
        EngineError::Unsupported(self.mysql_command_denied(privilege_name(wanted), table))
    }

    /// The refusal of the privileges MySQL calls `privileges` on `table`.
    pub(crate) fn mysql_command_denied(&self, privileges: &str, table: &str) -> String {
        alloc::format!(
            "{privileges} command denied to user {} for table '{}'",
            self.denied_account(),
            spg_sql::namespace::relname(table)
        )
    }

    /// The refusal of `wanted` on one column, errno 1143.
    pub(crate) fn column_denied(&self, (table, column): (&str, &str), wanted: u16) -> EngineError {
        EngineError::MysqlColumnDenied(alloc::format!(
            "{} command denied to user {} for column '{column}' in table '{}'",
            privilege_name(wanted),
            self.denied_account(),
            spg_sql::namespace::relname(table)
        ))
    }

    /// The account a refusal names: the login and where it comes from, or
    /// the account a trigger runs as.
    fn denied_account(&self) -> String {
        match self.session_param(DEFINER_KEY) {
            Some(definer) => alloc::format!("'{definer}'@'%'"),
            None => alloc::format!("'{}'@'{}'", self.session_user(), self.client_host()),
        }
    }

    /// A missing table refused as if it existed, unless the session holds
    /// the privilege `stmt` wants of it for every table there may be.
    pub(crate) fn mysql_hide_missing(&self, e: EngineError, stmt: Option<&Wants>) -> EngineError {
        let (EngineError::Storage(StorageError::TableNotFound { name }), Some(w)) = (&e, stmt)
        else {
            return e;
        };
        let bare = spg_sql::namespace::relname(name);
        let wanted = match &w.target {
            Some(t) if spg_sql::namespace::relname(t).eq_ignore_ascii_case(bare) => w.verb,
            _ => priv_bits::SELECT,
        };
        if self.mysql_sees_missing(name, wanted) {
            return e;
        }
        self.relation_denied(name, wanted)
    }

    /// Whether `wanted` on any table under `key`'s database and schema is
    /// held without a grant on the table: a superuser's, an account tier's
    /// or a predefined role's, or the database's or the schema's owner's
    /// (MySQL's privilege on `db.*`).
    pub(crate) fn mysql_sees_missing(&self, key: &str, wanted: u16) -> bool {
        let roles = self.effective_users().effective_roles(self.current_role());
        let baseline = self.coarse_tier_privs() | crate::predefined_roles::table_privs(&roles);
        if self.is_superuser() || baseline & wanted == wanted {
            return true;
        }
        let db = spg_sql::namespace::database_of(key).filter(|d| !d.is_empty());
        if db.is_some_and(|d| {
            self.mysql_database_exists(d)
                && self
                    .require_owner(self.database_owner(d), String::new)
                    .is_ok()
        }) {
            return true;
        }
        let schema = spg_sql::namespace::schema_of(key);
        crate::schema_acl::schema_owner(self.active_catalog(), schema)
            .is_some_and(|o| self.acts_as_owner(o))
    }

    /// Every privilege the session's role holds on the table or view
    /// `name`, or on a column of it; `None` when there is neither.
    pub(crate) fn mysql_relation_privs(&self, name: &str) -> Option<u16> {
        let cat = self.active_catalog();
        let role = self.current_role();
        let roles = self.effective_users().effective_roles(role);
        let held = if let Some(held) = self.view_privs(name, role) {
            let column = self.view_columns_readable(name, &ColRead::default(), &roles);
            held | if column { priv_bits::SELECT } else { 0 }
        } else {
            let schema = cat.get(name)?.schema();
            let columns = schema.columns.iter().map(|c| column_privs(c, &roles));
            columns.fold(
                privs_of_roles(schema, self.table_owner(schema), &roles),
                |a, b| a | b,
            )
        };
        if self.is_superuser() {
            return Some(priv_bits::ALL);
        }
        Some(held | self.coarse_tier_privs() | crate::predefined_roles::table_privs(&roles))
    }

    /// The host part MySQL gives the login: the client's address, or
    /// `localhost` for a session with no socket.
    pub(crate) fn client_host(&self) -> String {
        self.client_address()
            .unwrap_or_else(|| String::from("localhost"))
    }
}

/// MySQL's name for the privilege: TRUNCATE needs its DROP.
fn privilege_name(wanted: u16) -> &'static str {
    [
        (priv_bits::SELECT, "SELECT"),
        (priv_bits::INSERT, "INSERT"),
        (priv_bits::UPDATE, "UPDATE"),
        (priv_bits::DELETE, "DELETE"),
        (priv_bits::TRUNCATE, "DROP"),
        (priv_bits::REFERENCES, "REFERENCES"),
        (priv_bits::TRIGGER, "TRIGGER"),
    ]
    .iter()
    .find(|(bit, _)| wanted & bit != 0)
    .map_or("SELECT", |(_, name)| name)
}

/// The privilege a MySQL statement wants of its target table, and the
/// target; any other table it names is read.
pub(crate) struct Wants {
    target: Option<String>,
    verb: u16,
}

impl Wants {
    /// What `stmt` wants, on a MySQL session.
    pub(crate) fn of(engine: &Engine, stmt: &Statement) -> Option<Self> {
        if !engine.sess().speaks_mysql {
            return None;
        }
        let (target, verb) = match stmt {
            Statement::Select(_) => (None, priv_bits::SELECT),
            Statement::Insert(i) => (Some(i.table.clone()), priv_bits::INSERT),
            Statement::Update(u) => (Some(u.table.clone()), priv_bits::UPDATE),
            Statement::Delete(d) => (Some(d.table.clone()), priv_bits::DELETE),
            Statement::CreateTrigger(t) if t.mysql_body.is_some() => {
                (Some(t.table.clone()), priv_bits::TRIGGER)
            }
            _ => return None,
        };
        Some(Self { target, verb })
    }
}
