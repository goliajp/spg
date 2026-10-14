//! A dictionary's options: what its template makes of them, checked as
//! PostgreSQL 18.6 checks them, and how `pg_ts_dict` writes them.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::{Catalog, OidClass, TsDictDef};

use super::super::conversions::written;
use super::super::owner_checks::written as shown;
use super::raised;
use crate::EngineError;
use crate::fts::{Lang, TsDict};

/// PostgreSQL's `parse_bool`: the words and their unique prefixes.
fn boolean(v: &str) -> Option<bool> {
    let v = v.trim().to_ascii_lowercase();
    let prefix = |w: &str| !v.is_empty() && w.starts_with(v.as_str());
    match v.as_str() {
        "1" | "on" => Some(true),
        "0" | "off" => Some(false),
        _ if prefix("true") || prefix("yes") => Some(true),
        _ if prefix("false") || prefix("no") => Some(false),
        _ => None,
    }
}

fn stopwords(v: &str) -> Result<Lang, EngineError> {
    Lang::from_name(v).ok_or_else(|| {
        raised(
            "F0000",
            format!(
                "could not open stop-word file \"/usr/share/postgresql/18/tsearch_data/{}.stop\": \
                 No such file or directory",
                v.to_ascii_lowercase()
            ),
        )
    })
}

/// What `template` makes of `options`: the stemmer, the stopword list and
/// whether a word that is not a stopword is accepted.
pub(super) fn compile(
    template: &str,
    options: &[(String, String)],
) -> Result<(Option<Lang>, Option<Lang>, bool), EngineError> {
    let (mut stem, mut stop, mut accept) = (None, None, true);
    match template {
        "simple" => {
            for (k, v) in options {
                match k.as_str() {
                    "stopwords" => stop = Some(stopwords(v)?),
                    "accept" => {
                        accept = boolean(v).ok_or_else(|| {
                            raised("42601", String::from("accept requires a Boolean value"))
                        })?;
                    }
                    other => {
                        return Err(raised(
                            "22023",
                            format!("unrecognized simple dictionary parameter: \"{other}\""),
                        ));
                    }
                }
            }
        }
        _ => {
            for (k, v) in options {
                match k.as_str() {
                    "stopwords" => stop = Some(stopwords(v)?),
                    "language" => {
                        stem = Some(Lang::from_name(v).ok_or_else(|| {
                            raised(
                                "42704",
                                format!(
                                    "no Snowball stemmer available for language \"{}\" and \
                                     encoding \"UTF8\"",
                                    v.to_ascii_lowercase()
                                ),
                            )
                        })?);
                    }
                    other => {
                        return Err(raised(
                            "22023",
                            format!("unrecognized Snowball parameter: \"{other}\""),
                        ));
                    }
                }
            }
            if stem.is_none() {
                return Err(raised("22023", String::from("missing Language parameter")));
            }
        }
    }
    Ok((stem, stop, accept))
}

/// The template a TEMPLATE option names, as `simple` or `snowball`.
pub(super) fn template(written_name: &str) -> Result<&'static str, EngineError> {
    let (schema, bare) = written(written_name);
    let bare = bare.to_ascii_lowercase();
    if schema.is_some_and(|s| s != "pg_catalog") {
        return Err(missing_template(written_name));
    }
    match bare.as_str() {
        "simple" => Ok("simple"),
        "snowball" => Ok("snowball"),
        "ispell" | "synonym" | "thesaurus" => Err(raised(
            "0A000",
            format!("text search template \"{bare}\" is not supported"),
        )),
        _ => Err(missing_template(written_name)),
    }
}

fn missing_template(name: &str) -> EngineError {
    raised(
        "42704",
        format!("text search template \"{}\" does not exist", shown(name)),
    )
}

/// The dictionary `def` performs.
pub(crate) fn made(cat: &Catalog, def: &TsDictDef) -> TsDict {
    let (stem, stop, accept) =
        compile(&def.template, &def.options).expect("checked when made or altered");
    TsDict::Made {
        oid: cat.oid_of(OidClass::TsDict, &def.key).unwrap_or(0),
        stem,
        stop,
        accept,
    }
}

/// `pg_ts_dict.dictinitoption`: `stopwords = 'english', accept = 'false'`.
pub(crate) fn init_option(def: &TsDictDef) -> Option<String> {
    let each: Vec<String> = def
        .options
        .iter()
        .map(|(k, v)| format!("{k} = '{}'", v.replace('\'', "''")))
        .collect();
    (!each.is_empty()).then(|| each.join(", "))
}
