//! Who may cancel or end another connection.
//!
//! PostgreSQL 18.6 (`pg_cancel_backend`, `pg_terminate_backend`): a
//! superuser may signal anyone; anyone else only a connection whose role
//! they hold the privileges of (themselves included), or any connection
//! once they hold the privileges of `pg_signal_backend`, and never one a
//! superuser logged in as. MySQL 9.7.4 (`KILL [QUERY | CONNECTION]`): a
//! thread is its owner's to kill; another account's needs CONNECTION_ADMIN,
//! and still not an account with SYSTEM_USER. SPG has no dynamic
//! privileges, so `pg_signal_backend` stands in for CONNECTION_ADMIN and
//! the SUPERUSER attribute for SYSTEM_USER.
//!
//! The check runs where the function or statement is evaluated, against
//! the login role the host recorded for the target connection. An id no
//! connection carries is left to the host, which answers it as unknown.

use alloc::borrow::Cow;

use crate::{BackendRoleFn, Engine, EngineError};

impl Engine {
    /// Inject the host's lookup of the role a live connection logged in as.
    pub fn set_backend_role_fn(&mut self, f: BackendRoleFn) {
        crate::host::set_backend_role(f);
    }

    fn holds_role_privileges(&self, role: &str) -> bool {
        self.effective_users()
            .effective_roles(self.current_role())
            .iter()
            .any(|r| r.eq_ignore_ascii_case(role))
    }

    /// PostgreSQL's refusal to let the current role cancel (or, with
    /// `terminate`, end) connection `pid`.
    pub(crate) fn require_may_signal(&self, pid: u32, terminate: bool) -> Result<(), EngineError> {
        let Some(target) = crate::host::backend_role(pid) else {
            return Ok(());
        };
        let superuser_target = self.role_is_superuser(&target);
        if self.is_superuser()
            || (!superuser_target
                && (self.holds_role_privileges(&target)
                    || self.holds_role_privileges("pg_signal_backend")))
        {
            return Ok(());
        }
        let (what, detail) = match (terminate, superuser_target) {
            (false, true) => (
                "cancel query",
                "Only roles with the SUPERUSER attribute may cancel queries of roles with the \
                 SUPERUSER attribute.",
            ),
            (true, true) => (
                "terminate process",
                "Only roles with the SUPERUSER attribute may terminate processes of roles with \
                 the SUPERUSER attribute.",
            ),
            (false, false) => (
                "cancel query",
                "Only roles with privileges of the role whose query is being canceled or with \
                 privileges of the \"pg_signal_backend\" role may cancel this query.",
            ),
            (true, false) => (
                "terminate process",
                "Only roles with privileges of the role whose process is being terminated or \
                 with privileges of the \"pg_signal_backend\" role may terminate this process.",
            ),
        };
        Err(EngineError::Raised {
            sqlstate: Cow::Borrowed("42501"),
            message: alloc::format!("permission denied to {what}\nDETAIL:  {detail}"),
        })
    }

    /// MySQL's refusal to let this session kill thread `pid`: it is not the
    /// owner, and lacks the privilege to kill another account's thread.
    pub(crate) fn require_may_kill(&self, pid: u32) -> Result<(), EngineError> {
        let Some(target) = crate::host::backend_role(pid) else {
            return Ok(());
        };
        let owner = target.eq_ignore_ascii_case(self.session_user());
        let admin =
            self.holds_role_privileges("pg_signal_backend") && !self.role_is_superuser(&target);
        if self.is_superuser() || owner || admin {
            return Ok(());
        }
        Err(EngineError::NotThreadOwner(pid))
    }
}

#[cfg(test)]
mod tests {
    use alloc::string::String;

    use crate::{Engine, EngineError};

    // ids no other test names; the host hook is process-wide
    const B: u32 = 0x7fff_0b01;
    const SU: u32 = 0x7fff_0b02;
    const A2: u32 = 0x7fff_0b03;

    fn role_of(pid: u32) -> Option<String> {
        match pid {
            B => Some(String::from("b")),
            SU => Some(String::from("su")),
            A2 => Some(String::from("a")),
            _ => None,
        }
    }

    /// What `KILL` gives a password-verified MySQL session of `user`. With no
    /// signal hook, a permitted kill reaches the host and reads as unknown.
    fn kill_as(e: &mut Engine, user: &str, sql: &str) -> EngineError {
        e.set_session_user(user);
        e.set_session_authenticated();
        e.execute(sql).expect_err(sql)
    }

    // MySQL 9.7.4: another account's thread is 1095 without
    // CONNECTION_ADMIN, and a SYSTEM_USER account's even with it; the owner
    // may kill its own other sessions
    #[test]
    fn kill_needs_the_owner_or_the_privilege() {
        let mut e = Engine::new();
        e.set_backend_role_fn(role_of);
        e.set_mysql_wire_session();
        for sql in [
            "CREATE ROLE a LOGIN PASSWORD 'pw'",
            "CREATE ROLE b LOGIN PASSWORD 'pw'",
            "CREATE ROLE c LOGIN PASSWORD 'pw'",
            "CREATE ROLE su SUPERUSER LOGIN PASSWORD 'pw'",
            "GRANT pg_signal_backend TO c",
        ] {
            e.execute(sql).expect(sql);
        }
        let refused = EngineError::NotThreadOwner;
        let reached = EngineError::UnknownThreadId;
        let cases = [
            ("a", alloc::format!("KILL QUERY {B}"), refused(B)),
            ("a", alloc::format!("KILL {B}"), refused(B)),
            ("a", alloc::format!("KILL CONNECTION {SU}"), refused(SU)),
            ("c", alloc::format!("KILL QUERY {SU}"), refused(SU)),
            ("c", alloc::format!("KILL {SU}"), refused(SU)),
            ("a", alloc::format!("KILL {A2}"), reached(A2)),
            ("c", alloc::format!("KILL QUERY {B}"), reached(B)),
            ("su", alloc::format!("KILL {B}"), reached(B)),
            ("a", String::from("KILL 999999"), reached(999_999)),
        ];
        for (user, sql, want) in cases {
            let got = kill_as(&mut e, user, &sql);
            assert_eq!(
                alloc::format!("{got:?}"),
                alloc::format!("{want:?}"),
                "{user}: {sql}"
            );
        }
    }
}
