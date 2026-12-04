//! 9.2.0 — a view's `WITH (…)` options: `security_invoker`,
//! `security_barrier` and `check_option`.
//!
//! PostgreSQL 18.6, measured: the options are kept as written (a bare name
//! as `true`) and shown in `pg_class.reloptions`; `ALTER VIEW … SET`
//! replaces an option and moves it to the end, `RESET` removes it. A
//! `security_invoker` view reads its relations as the role reading the
//! view, not as the view's owner.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{AlterViewOptions, RelOption, ViewCheckOption};

use crate::{Engine, EngineError, QueryResult};

fn invalid(msg: String) -> EngineError {
    EngineError::Unsupported(msg)
}

fn is_bool(v: &str) -> Option<bool> {
    match v.to_ascii_lowercase().as_str() {
        "true" | "t" | "on" | "yes" | "y" | "1" => Some(true),
        "false" | "f" | "off" | "no" | "n" | "0" => Some(false),
        _ => None,
    }
}

/// PostgreSQL's refusal of a `check_option` value.
pub(crate) fn invalid_check_option(value: &str) -> EngineError {
    invalid(alloc::format!(
        "invalid value for enum option \"check_option\": {value}\nDETAIL:  Valid values are \"local\" and \"cascaded\"."
    ))
}

/// `check_option`'s value, refused as PostgreSQL refuses it.
fn check_option_of(value: &str) -> Result<ViewCheckOption, EngineError> {
    match value.to_ascii_lowercase().as_str() {
        "local" => Ok(ViewCheckOption::Local),
        "cascaded" => Ok(ViewCheckOption::Cascaded),
        _ => Err(invalid_check_option(value)),
    }
}

/// The options kept for a view, checked; `check_option` goes to `check`.
fn checked(
    opts: &[RelOption],
    check: &mut Option<ViewCheckOption>,
) -> Result<Vec<RelOption>, EngineError> {
    let mut kept: Vec<RelOption> = Vec::new();
    for (name, value) in opts {
        match name.as_str() {
            "check_option" => *check = Some(check_option_of(value)?),
            "security_barrier" | "security_invoker" => {
                if is_bool(value).is_none() {
                    return Err(invalid(alloc::format!(
                        "invalid value for boolean option \"{name}\": {value}"
                    )));
                }
                kept.retain(|(n, _)| n != name);
                kept.push((name.clone(), value.clone()));
            }
            _ => {
                return Err(invalid(alloc::format!("unrecognized parameter \"{name}\"")));
            }
        }
    }
    Ok(kept)
}

impl Engine {
    /// `CREATE VIEW … WITH (…)`: the options checked, `check_option` moved
    /// into the statement's check option. An invalid `check_option` comes
    /// back to be refused once the view proves updatable, PG's order.
    pub(crate) fn take_view_options(
        &self,
        s: &mut spg_sql::ast::CreateViewStatement,
    ) -> Result<(Vec<RelOption>, Option<String>), EngineError> {
        let mut opts = core::mem::take(&mut s.options);
        let bad = opts
            .iter()
            .find(|(n, v)| n == "check_option" && check_option_of(v).is_err())
            .map(|(_, v)| v.clone());
        if bad.is_some() {
            opts.retain(|(n, _)| n != "check_option");
            s.check_option = Some(ViewCheckOption::Cascaded);
        }
        // MySQL's ALTER VIEW keeps the SQL SECURITY it does not write; its
        // CREATE OR REPLACE goes back to DEFINER
        if s.alter
            && !opts.iter().any(|(n, _)| n == "security_invoker")
            && self.view_is_security_invoker(&self.active_catalog().view_key(&s.name))
        {
            opts.push(("security_invoker".into(), "true".into()));
        }
        Ok((checked(&opts, &mut s.check_option)?, bad))
    }

    /// A check option is only for a view a write can go through.
    pub(crate) fn require_check_option_target(&self, key: &str) -> Result<(), EngineError> {
        match crate::dml::why_view_not_updatable(self.active_catalog(), key) {
            None => Ok(()),
            Some(why) => Err(invalid(alloc::format!(
                "WITH CHECK OPTION is supported only on automatically updatable views\nHINT:  {why}"
            ))),
        }
    }

    /// The options a view made under `key` keeps.
    pub(crate) fn store_view_options(&mut self, key: &str, opts: Vec<RelOption>) {
        if let Some(oid) = self.view_oid(key) {
            self.active_catalog_mut().set_view_options(oid, opts);
        }
    }

    /// Whether the view `key` reads as the role reading it.
    pub(crate) fn view_is_security_invoker(&self, key: &str) -> bool {
        self.view_oid(key).is_some_and(|oid| {
            self.active_catalog()
                .view_options_of(oid)
                .iter()
                .any(|(n, v)| n == "security_invoker" && is_bool(v) == Some(true))
        })
    }

    /// `ALTER VIEW … SET (…)` / `RESET (…)`.
    pub(crate) fn exec_alter_view_options(
        &mut self,
        a: &AlterViewOptions,
    ) -> Result<QueryResult, EngineError> {
        let done = QueryResult::CommandOk {
            affected: 0,
            modified_catalog: true,
        };
        let Some(oid) = self.view_oid(&a.name) else {
            if a.if_exists {
                self.notice(alloc::format!(
                    "relation \"{}\" does not exist, skipping",
                    spg_sql::namespace::bare_of(&a.name)
                ));
                return Ok(done);
            }
            return Err(crate::acl::list::relation_missing(
                self.active_catalog(),
                &a.name,
            ));
        };
        self.require_alter_owner(spg_sql::ast::AlterObjectKind::View, &a.name, None)?;
        let mut check = None;
        let set = checked(&a.set, &mut check)?;
        let mut opts = self.active_catalog().view_options_of(oid).to_vec();
        opts.retain(|(n, _)| !set.iter().any(|(s, _)| s == n) && !a.reset.contains(n));
        opts.extend(set);
        let cat = self.active_catalog_mut();
        cat.set_view_options(oid, opts);
        if check.is_some() || a.reset.iter().any(|n| n == "check_option") {
            let code = match check {
                None => 0,
                Some(ViewCheckOption::Local) => 1,
                Some(ViewCheckOption::Cascaded) => 2,
            };
            cat.set_view_check_option(&a.name, code);
            if code != 0 {
                self.require_check_option_target(&a.name)?;
            }
        }
        Ok(done)
    }
}

/// `pg_class.reloptions` of a view: its options, then its check option.
pub(crate) fn reloptions(cat: &spg_storage::Catalog, key: &str, oid: i64) -> Vec<String> {
    let mut out: Vec<String> = u32::try_from(oid)
        .map(|o| cat.view_options_of(o))
        .unwrap_or_default()
        .iter()
        .map(|(n, v)| alloc::format!("{n}={v}"))
        .collect();
    match cat.views_all().get(key).map_or(0, |v| v.check_option) {
        1 => out.push(String::from("check_option=local")),
        2 => out.push(String::from("check_option=cascaded")),
        _ => {}
    }
    out
}
