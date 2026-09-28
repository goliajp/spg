//! The account operations the engine offers its hosts.

use super::*;

impl Engine {
    /// v4.1 `SHOW USERS` — `(name, role)` per row, ordered by name.
    pub(crate) fn exec_show_users(&self) -> QueryResult {
        let columns = alloc::vec![
            ColumnSchema::new("name", DataType::Text, false),
            ColumnSchema::new("role", DataType::Text, false),
        ];
        let rows: Vec<Row<'static>> = self
            .world
            .users
            .iter()
            .map(|(name, rec)| {
                Row::new(alloc::vec![
                    Value::text(name.to_string()),
                    Value::text(rec.role.as_str().to_string()),
                ])
            })
            .collect();
        QueryResult::Rows { columns, rows }
    }
    /// `salt` is supplied by the caller (the host has a random
    /// source; the engine is `no_std`). Caller should pass a fresh
    /// 16-byte random value per user.
    pub fn create_user(
        &mut self,
        name: &str,
        password: &str,
        role: Role,
        salt: [u8; 16],
    ) -> Result<(), UserError> {
        // v7.37 (round 828) — through the role router: inside a
        // transaction this writes the TX's shadow store, so ROLLBACK
        // undoes it and COMMIT publishes it, exactly like the catalog.
        self.role_ddl_users_mut()
            .create(name, password, role, salt)?;
        // v4.8: also derive SCRAM-SHA-256 secrets so PG-wire SASL
        // auth can verify without re-running PBKDF2 per attempt.
        // Uses a fresh salt from the host RNG (falls back to a
        // deterministic per-username salt when no RNG is wired, same
        // as the legacy hash path).
        let scram_salt = self.salt_fn.map_or_else(
            || {
                let mut s = [0u8; SCRAM_SALT_LEN];
                let digest = spg_crypto::hash(name.as_bytes());
                // Use bytes 16..32 of BLAKE3 so we don't reuse the
                // exact same fallback salt as the BLAKE3 hash path.
                s.copy_from_slice(&digest[16..32]);
                s
            },
            |f| f(),
        );
        self.role_ddl_users_mut()
            .enable_scram(name, password, scram_salt, SCRAM_DEFAULT_ITERS)?;
        Ok(())
    }

    pub fn drop_user(&mut self, name: &str) -> Result<(), UserError> {
        self.role_ddl_users_mut().drop(name)
    }

    /// v7.39 (round 750) — the engine half of `ALTER ROLE … PASSWORD`:
    /// rotate every derived credential form, then re-derive the
    /// SCRAM-SHA-256 verifier with a fresh salt (the same source
    /// `create_user` uses). `None` clears the credential entirely.
    pub fn alter_user_password(
        &mut self,
        name: &str,
        password: Option<&str>,
    ) -> Result<(), UserError> {
        let salt = self.salt_fn.map_or_else(
            || {
                let mut s_bytes = [0u8; 16];
                let digest = spg_crypto::hash(name.as_bytes());
                s_bytes.copy_from_slice(&digest[..16]);
                s_bytes
            },
            |f| f(),
        );
        self.role_ddl_users_mut()
            .set_password(name, password, salt)?;
        if let Some(p) = password {
            let scram_salt = self.salt_fn.map_or_else(
                || {
                    let mut s = [0u8; SCRAM_SALT_LEN];
                    let digest = spg_crypto::hash(name.as_bytes());
                    s.copy_from_slice(&digest[16..32]);
                    s
                },
                |f| f(),
            );
            self.role_ddl_users_mut()
                .enable_scram(name, p, scram_salt, SCRAM_DEFAULT_ITERS)?;
        }
        Ok(())
    }

    pub fn verify_user(&self, name: &str, password: &str) -> Option<Role> {
        self.world.users.verify(name, password)
    }

    /// v7.39 (round 750) — whether a role currently carries a SCRAM
    /// verifier (the rotation pins read it; pgwire uses richer paths).
    #[must_use]
    pub fn user_scram(&self, name: &str) -> Option<()> {
        self.world
            .users
            .get(name)
            .and_then(|r| r.scram().map(|_| ()))
    }
}
