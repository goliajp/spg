//! USAGE where a definition names a type, a built-in one too: PostgreSQL
//! 18.6 refuses a column, a domain's base, a composite field, and a
//! function's argument or result of a type the role may not use, an array
//! being checked as its element type; a cast only in a view's query
//! (`ddl::view_usage`), and a PL/pgSQL variable not at all.

use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::{ColumnSchema, DataType, priv_bits};

use super::type_privs;
use crate::{Engine, EngineError};

impl Engine {
    /// USAGE on the type of every column of a relation being made.
    pub(crate) fn require_columns_type_usage(
        &self,
        cols: &[ColumnSchema],
    ) -> Result<(), EngineError> {
        for c in cols {
            let user = [
                &c.user_enum_type,
                &c.user_domain_type,
                &c.user_composite_type,
            ];
            let mut named = false;
            for key in user.into_iter().flatten() {
                named = true;
                self.require_type_usage(key)?;
            }
            if !named {
                self.require_data_type_usage(c.ty)?;
            }
        }
        Ok(())
    }

    /// USAGE on the built-in type a column or argument of `ty` has.
    pub(crate) fn require_data_type_usage(&self, ty: DataType) -> Result<(), EngineError> {
        self.require_builtin_type_usage(crate::system_catalog::pg_type_oid(ty))
    }

    /// USAGE on the built-in type `oid`. A type nobody granted or revoked
    /// on is anyone's to use.
    pub(crate) fn require_builtin_type_usage(&self, oid: i64) -> Result<(), EngineError> {
        let oid = crate::conversions::array_oid_element(oid).unwrap_or(oid);
        let cat = self.active_catalog();
        let Some(acl) = u32::try_from(oid).ok().and_then(|o| cat.type_acl_of(o)) else {
            return Ok(());
        };
        if self.is_superuser() {
            return Ok(());
        }
        let roles = self.effective_users().effective_roles(self.current_role());
        if type_privs(Some(acl), &self.bootstrap_role(), &roles) & priv_bits::USAGE != 0 {
            return Ok(());
        }
        let name = crate::conversions::regtype_oid_to_name_owned(oid).unwrap_or_default();
        Err(EngineError::Unsupported(alloc::format!(
            "permission denied for type {name}"
        )))
    }

    /// USAGE on each type a definition writes, `[]`, a typmod, `SETOF`
    /// and the columns of `TABLE (…)` included; a name that is no type is
    /// someone else's problem.
    pub(crate) fn require_written_type_usage(&self, written: &str) -> Result<(), EngineError> {
        let w = written.trim();
        if let Some(cols) = strip_word(w, "table")
            .and_then(|r| r.trim_start().strip_prefix('('))
            .and_then(|r| r.strip_suffix(')'))
        {
            for col in top_level_items(cols) {
                let ty = col
                    .trim()
                    .split_once(char::is_whitespace)
                    .map_or("", |(_, t)| t);
                self.require_written_type_usage(ty)?;
            }
            return Ok(());
        }
        let mut t = strip_word(w, "setof").map_or(w, str::trim_start);
        while let Some(e) = t.strip_suffix("[]") {
            t = e.trim_end();
        }
        // the typmod goes, `timestamp(3) with time zone` keeping its words
        let t = match t.split_once('(') {
            Some((head, rest)) => {
                let tail = rest.split_once(')').map_or("", |(_, r)| r);
                alloc::format!("{} {}", head.trim_end(), tail.trim_start())
            }
            None => String::from(t),
        };
        let t = t.trim();
        if let Some(key) = self.active_catalog().user_type_key(t) {
            return self.require_type_usage(&key);
        }
        let lower = t.to_ascii_lowercase();
        let bare = lower.strip_prefix("pg_catalog.").unwrap_or(&lower);
        match crate::conversions::regtype_name_to_oid(bare) {
            Some(oid) => self.require_builtin_type_usage(oid),
            None => Ok(()),
        }
    }
}

/// `s` after a leading `word` followed by a space or `(`.
fn strip_word<'s>(s: &'s str, word: &str) -> Option<&'s str> {
    let head = s.get(..word.len())?;
    let rest = &s[word.len()..];
    (head.eq_ignore_ascii_case(word) && rest.starts_with([' ', '('])).then_some(rest)
}

/// `s` split at the commas outside parentheses.
fn top_level_items(s: &str) -> Vec<String> {
    let mut items = Vec::new();
    let (mut depth, mut cur) = (0u32, String::new());
    for ch in s.chars() {
        match ch {
            '(' => depth += 1,
            ')' => depth = depth.saturating_sub(1),
            ',' if depth == 0 => {
                items.push(core::mem::take(&mut cur));
                continue;
            }
            _ => {}
        }
        cur.push(ch);
    }
    items.push(cur);
    items
}
