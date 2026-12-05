//! What `CREATE COLLATION`'s options describe, checked the way
//! PostgreSQL checks them.

use alloc::format;
use alloc::string::String;

use spg_sql::namespace::bare_of;

use super::collations::refused;
use crate::EngineError;
use crate::collation_catalog::PG_COLLATIONS;

/// What `CREATE COLLATION`'s options describe.
pub(super) struct Described {
    pub(super) provider: u8,
    pub(super) deterministic: bool,
    pub(super) encoding: i32,
    pub(super) collate: Option<String>,
    pub(super) ctype: Option<String>,
    pub(super) locale: Option<String>,
    pub(super) version: Option<String>,
    pub(super) performed_as: String,
}

fn parse_bool(v: &str) -> Option<bool> {
    match v.to_ascii_lowercase().as_str() {
        "true" | "on" | "yes" | "1" | "t" => Some(true),
        "false" | "off" | "no" | "0" | "f" => Some(false),
        _ => None,
    }
}

/// The version PostgreSQL's own row for the same locale records.
fn version_of(provider: u8, locale: &str) -> Option<String> {
    PG_COLLATIONS
        .iter()
        .find(|r| {
            r.2.as_bytes().first() == Some(&provider)
                && (r.5 == Some(locale) || r.7 == Some(locale))
        })
        .or_else(|| {
            PG_COLLATIONS
                .iter()
                .find(|r| provider == b'i' && r.1 == "und-x-icu")
        })
        .and_then(|r| r.9.map(String::from))
}

/// What `CREATE COLLATION`'s options describe, and the notice PG gives
/// when it rewrote an ICU locale into its standard form.
pub(super) fn describe(
    name: &str,
    options: &[(String, String)],
) -> Result<(Described, Option<String>), EngineError> {
    let mut get = |key: &str| {
        options
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.clone())
    };
    for (k, _) in options {
        if !matches!(
            k.as_str(),
            "provider"
                | "locale"
                | "lc_collate"
                | "lc_ctype"
                | "deterministic"
                | "version"
                | "rules"
        ) {
            return Err(refused(format!(
                "collation attribute \"{k}\" not recognized"
            )));
        }
    }
    let locale = get("locale");
    let (lc_collate, lc_ctype) = (get("lc_collate"), get("lc_ctype"));
    if locale.is_some() && (lc_collate.is_some() || lc_ctype.is_some()) {
        return Err(refused(String::from(
            "conflicting or redundant options\nDETAIL:  LOCALE cannot be specified together with \
             LC_COLLATE or LC_CTYPE.",
        )));
    }
    let provider = match get("provider")
        .as_deref()
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        None | Some("libc") => b'c',
        Some("icu") => b'i',
        Some("builtin") => b'b',
        Some(other) => return Err(refused(format!("unrecognized collation provider: {other}"))),
    };
    let deterministic = match get("deterministic") {
        None => true,
        Some(v) => parse_bool(&v)
            .ok_or_else(|| refused(String::from("deterministic requires a Boolean value")))?,
    };
    let version = get("version");
    let bare = bare_of(name);
    let mut notice = None;
    let mut d = match provider {
        b'c' => {
            let collate = lc_collate.or_else(|| locale.clone()).ok_or_else(|| {
                refused(String::from("parameter \"lc_collate\" must be specified"))
            })?;
            let ctype = lc_ctype
                .or_else(|| locale.clone())
                .ok_or_else(|| refused(String::from("parameter \"lc_ctype\" must be specified")))?;
            if !crate::collate::is_builtin(&collate) || !crate::collate::is_supported(&collate) {
                return Err(refused(format!(
                    "could not create locale \"{collate}\": No such file or directory\nDETAIL:  \
                     The operating system could not find any locale data for the locale name \
                     \"{collate}\"."
                )));
            }
            Described {
                provider,
                deterministic,
                encoding: 6,
                version: version_of(b'c', &collate),
                performed_as: collate.clone(),
                collate: Some(collate),
                ctype: Some(ctype),
                locale: None,
            }
        }
        b'i' => {
            let written = locale
                .or(lc_collate)
                .ok_or_else(|| refused(String::from("parameter \"locale\" must be specified")))?;
            // performed under its `-x-icu` name, which is what makes the
            // comparison run ICU's rules rather than glibc's
            let locale = icu_locale_core::Locale::try_from_str(&written.replace('_', "-"))
                .map_or_else(|_| written.clone(), |l| l.to_string());
            if locale != written {
                notice = Some(format!(
                    "using standard form \"{locale}\" for ICU locale \"{written}\""
                ));
            }
            let performed_as = if crate::collate::Collated::resolve(&locale).is_some() {
                format!("{locale}-x-icu")
            } else {
                String::from("und-x-icu")
            };
            Described {
                provider,
                deterministic,
                encoding: -1,
                version: version_of(b'i', &locale),
                performed_as,
                collate: None,
                ctype: None,
                locale: Some(locale),
            }
        }
        _ => {
            let locale = locale
                .ok_or_else(|| refused(String::from("parameter \"locale\" must be specified")))?;
            let row = PG_COLLATIONS
                .iter()
                .find(|r| r.2 == "b" && r.7.is_some_and(|l| l.eq_ignore_ascii_case(&locale)))
                .ok_or_else(|| {
                    refused(format!(
                        "invalid locale name \"{locale}\" for builtin provider"
                    ))
                })?;
            Described {
                provider,
                deterministic,
                encoding: if row.7 == Some("C") { -1 } else { 6 },
                version: row.9.map(String::from),
                performed_as: String::from(row.1),
                collate: None,
                ctype: None,
                locale: Some(String::from(row.7.unwrap_or_default())),
            }
        }
    };
    if !deterministic {
        return Err(refused(String::from(
            "nondeterministic collations not supported with this provider",
        )));
    }
    if let Some(v) = version {
        if d.version.is_none() {
            return Err(refused(format!(
                "collation \"{bare}\" has no actual version, but a version was recorded"
            )));
        }
        d.version = Some(v);
    }
    Ok((d, notice))
}
