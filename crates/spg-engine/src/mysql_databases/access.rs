//! Who may make a database theirs with `USE db`, COM_INIT_DB or a database
//! named at login. MySQL 9.7.4, measured: an account holding no privilege
//! in `db` is refused with `ERROR 1044 (42000) Access denied for user
//! 'a'@'%' to database 'db'`, whether or not `db` exists (so the refusal
//! does not tell which databases exist) and for `mysql`,
//! `performance_schema` and `sys` too; `information_schema` is open to
//! every account. Any privilege in it lets an account in: one on the
//! database, or on any of its tables.
//!
//! Here a privilege in a database is: being a superuser, holding a
//! predefined role's or an account tier's privileges on every table
//! (MySQL's global privileges), owning the database, CREATE on it (which
//! PUBLIC does not hold by default, unlike CONNECT and TEMPORARY), or any
//! privilege on one of its tables or views. The datadir's own database,
//! where PostgreSQL's PUBLIC may connect, stays open to every account.

use alloc::string::String;

use spg_storage::priv_bits;

use crate::Engine;

impl Engine {
    /// Whether `role` may make `db` its MySQL database.
    #[must_use]
    pub fn mysql_database_open_to(&self, role: &str, db: &str) -> bool {
        if self.role_is_superuser(role)
            || db.eq_ignore_ascii_case("information_schema")
            || self.is_home_database(db)
        {
            return true;
        }
        let roles = self.effective_users().effective_roles(role);
        let tier = self.effective_users().get(role).map(|r| r.role);
        let tiered = tier.is_some_and(|t| t != crate::users::Role::None);
        if tiered || crate::predefined_roles::table_privs(&roles) != 0 {
            return true;
        }
        if !self.mysql_database_exists(db) {
            return false;
        }
        let owner = self.database_owner_name(db);
        if roles.iter().any(|r| r.eq_ignore_ascii_case(&owner))
            || self.database_privs_on(db, &roles) & priv_bits::CREATE != 0
        {
            return true;
        }
        let in_db = |key: &str| spg_sql::namespace::database_of(key) == Some(db);
        let cat = self.active_catalog();
        let on_table = cat.iter_tables().any(|t| {
            let s = t.schema();
            in_db(&s.name) && crate::acl::privs_of_roles(s, self.table_owner(s), &roles) != 0
        });
        on_table
            || (cat.views_all().keys())
                .filter(|k| in_db(k))
                .any(|k| self.view_privs(k, role).is_some_and(|p| p != 0))
    }

    /// The session's own check, for `USE db`: an unverified login keeps the
    /// superuser it is.
    pub(crate) fn mysql_may_use_database(&self, db: &str) -> bool {
        self.is_superuser() || self.mysql_database_open_to(self.current_role(), db)
    }

    /// MySQL's refusal of `db` to `user`, naming the account's host `%`.
    #[must_use]
    pub fn mysql_database_denied(user: &str, db: &str) -> String {
        alloc::format!("Access denied for user '{user}'@'%' to database '{db}'")
    }

    /// The datadir's own database: its name once it has one, else `spg`
    /// or, before any CREATE DATABASE, any name.
    fn is_home_database(&self, db: &str) -> bool {
        let cat = self.active_catalog();
        match cat.home_database() {
            Some(home) => home == db,
            None => db == "spg" || cat.created_databases().is_empty(),
        }
    }
}
