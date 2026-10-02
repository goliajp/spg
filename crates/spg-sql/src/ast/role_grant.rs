//! The options of `GRANT role TO member` and `REVOKE role FROM member`.

use alloc::string::String;
use core::fmt;

use super::RoleSpec;

/// GRANT: the options `WITH` sets (`None`: not said). REVOKE: `Some(false)`
/// on the one option `… OPTION FOR` takes back; all `None` drops the row.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RoleGrantOpts {
    pub admin: Option<bool>,
    pub inherit: Option<bool>,
    pub set: Option<bool>,
    pub granted_by: Option<RoleSpec>,
    /// REVOKE … CASCADE: take back what the grant made possible, too.
    pub cascade: bool,
}

impl RoleGrantOpts {
    /// The option slot `word` names.
    pub fn slot(&mut self, word: &str) -> Option<&mut Option<bool>> {
        match word.to_ascii_lowercase().as_str() {
            "admin" => Some(&mut self.admin),
            "inherit" => Some(&mut self.inherit),
            "set" => Some(&mut self.set),
            _ => None,
        }
    }

    pub(super) fn render(&self, grant: bool, out: &mut String) {
        use fmt::Write as _;
        let said: alloc::vec::Vec<String> = [
            ("ADMIN", self.admin),
            ("INHERIT", self.inherit),
            ("SET", self.set),
        ]
        .into_iter()
        .filter_map(|(w, v)| v.map(|v| alloc::format!("{w} {}", if v { "TRUE" } else { "FALSE" })))
        .collect();
        if grant && !said.is_empty() {
            let _ = write!(out, " WITH {}", said.join(", "));
        }
        if let Some(g) = &self.granted_by {
            let _ = write!(out, " GRANTED BY {g}");
        }
        if self.cascade {
            out.push_str(" CASCADE");
        }
    }

    /// REVOKE's `X OPTION FOR` prefix, if one option is taken back.
    pub(super) fn revoked_option(&self) -> Option<&'static str> {
        [
            ("ADMIN", self.admin),
            ("INHERIT", self.inherit),
            ("SET", self.set),
        ]
        .into_iter()
        .find(|(_, v)| *v == Some(false))
        .map(|(w, _)| w)
    }
}
