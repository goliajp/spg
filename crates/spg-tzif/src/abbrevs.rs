//! What a zone's abbreviations mean at a given time, as PostgreSQL reads a
//! time-zone abbreviation tied to a zone: the use in force then, else the
//! latest use before, else the earliest after.

use crate::{LocalType, Zone, global_db};

/// A designation that is not a word (`+05`, `-0330`) is no abbreviation.
fn is_word(abbr: &str) -> bool {
    abbr.bytes().next().is_some_and(|b| b.is_ascii_alphabetic())
}

impl Zone {
    /// Every use of each designation, as (from when, type, designation).
    fn uses(&self) -> Vec<(i64, LocalType, &str)> {
        let mut uses = vec![(i64::MIN, self.first, self.first_abbr.as_str())];
        for (&t, &ti) in self.transitions.iter().zip(&self.type_idx) {
            uses.push((t, self.types[ti], self.abbrs[ti].as_str()));
        }
        if let Some(f) = &self.footer {
            let from = self.transitions.last().copied().unwrap_or(i64::MIN);
            uses.push((from, f.std, f.std_name.as_str()));
            if let Some((dst, name, ..)) = &f.dst {
                uses.push((from, *dst, name.as_str()));
            }
        }
        uses
    }

    /// The type designation `abbr` names at `utc_secs`.
    pub fn abbrev_meaning(&self, abbr: &str, utc_secs: i64) -> Option<LocalType> {
        let uses = self.uses();
        let named = |u: &&(i64, LocalType, &str)| u.2.eq_ignore_ascii_case(abbr);
        let before = uses
            .iter()
            .filter(named)
            .filter(|u| u.0 <= utc_secs)
            .max_by_key(|u| u.0);
        let after = || {
            uses.iter()
                .filter(named)
                .filter(|u| u.0 > utc_secs)
                .min_by_key(|u| u.0)
        };
        before.or_else(after).map(|u| u.1)
    }

    /// The word designations the zone has used, each once.
    pub fn abbrevs(&self) -> Vec<String> {
        let mut out: Vec<String> = self
            .uses()
            .into_iter()
            .map(|u| u.2)
            .filter(|a| is_word(a))
            .map(String::from)
            .collect();
        out.sort();
        out.dedup();
        out
    }
}

/// `zone`'s meaning for `abbr` at `utc_micros`: (UTC offset in seconds,
/// daylight time). A designation the zone never used is `None`, or with
/// `fallback` the zone's own offset then, as PostgreSQL reads an
/// abbreviation tied to a zone whose data no longer names it (`ART`).
pub fn tz_abbrev_meaning(
    zone: &str,
    abbr: &str,
    utc_micros: i64,
    fallback: bool,
) -> Option<(i64, bool)> {
    let z = global_db()?.zone(zone)?;
    let secs = utc_micros.div_euclid(1_000_000);
    let t = match z.abbrev_meaning(abbr, secs) {
        Some(t) => t,
        None if fallback => z.type_at_utc(secs),
        None => return None,
    };
    Some((t.utoff_secs, t.is_dst))
}

/// The word designations `zone` has used.
pub fn tz_zone_abbrevs(zone: &str) -> Vec<String> {
    global_db()
        .and_then(|db| db.zone(zone))
        .map_or_else(Vec::new, |z| z.abbrevs())
}
