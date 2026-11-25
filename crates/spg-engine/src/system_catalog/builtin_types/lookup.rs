//! Lookups into the built-in type table, split into fields once.

use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;

use super::TYPES;

/// The table split into fields once, with each row's index by oid and by
/// typname: every column `pg_attribute` lists looks its type up here, and
/// splitting the whole table per lookup made that query cost milliseconds.
pub(super) struct Parsed {
    pub(super) rows: Vec<Vec<&'static str>>,
    by_oid: BTreeMap<i64, usize>,
    by_name: BTreeMap<&'static str, usize>,
    by_relid: BTreeMap<i64, i64>,
}

static PARSED: spin::Once<Parsed> = spin::Once::new();

pub(super) fn parsed() -> &'static Parsed {
    PARSED.call_once(|| {
        let rows: Vec<Vec<&str>> = TYPES.lines().map(|l| l.split('|').collect()).collect();
        let by_oid = (rows.iter().enumerate())
            .filter_map(|(i, f)| Some((f[0].parse().ok()?, i)))
            .collect();
        let by_name = rows.iter().enumerate().map(|(i, f)| (f[1], i)).collect();
        let by_relid = (rows.iter())
            .filter_map(|f| Some((f[8].parse().ok().filter(|r| *r != 0)?, f[0].parse().ok()?)))
            .collect();
        Parsed {
            rows,
            by_oid,
            by_name,
            by_relid,
        }
    })
}

/// The name `format_type` gives a built-in type: its own, and an array
/// (`_x`, unlike `int2vector`, which also has an element) as its
/// element's with `[]`.
pub(crate) fn name(oid: i64) -> Option<String> {
    let f = fields(oid)?;
    match f[11].parse::<i64>().unwrap_or(0) {
        elem if elem != 0 && f[1].starts_with('_') => Some(alloc::format!("{}[]", name(elem)?)),
        _ => Some(String::from(f[1])),
    }
}

fn fields(oid: i64) -> Option<&'static [&'static str]> {
    let p = parsed();
    p.by_oid.get(&oid).map(|&i| p.rows[i].as_slice())
}

/// A built-in type's own `typname`, `_int4` for `integer[]`.
pub(crate) fn typname(oid: i64) -> Option<&'static str> {
    fields(oid).map(|f| f[1])
}

/// The built-in type a name spells, an array as `x[]` or `_x`.
pub(crate) fn oid_of(written: &str) -> Option<i64> {
    let lower = written.trim().to_ascii_lowercase();
    let typname = match lower.strip_suffix("[]") {
        Some(elem) => alloc::format!("_{elem}"),
        None => lower,
    };
    let p = parsed();
    p.by_name
        .get(typname.as_str())
        .and_then(|&i| p.rows[i][0].parse().ok())
}

/// How a built-in type is laid out: `typlen`, `typbyval`, `typalign` and
/// `typstorage`.
pub(crate) fn layout(oid: i64) -> Option<(i16, bool, &'static str, &'static str)> {
    let f = fields(oid)?;
    Some((f[2].parse().unwrap_or(-1), f[3] == "t", f[27], f[28]))
}

/// A built-in type's `typcategory` and whether it is the preferred type of
/// that category, and its `typelem`.
pub(crate) fn category(oid: i64) -> Option<(u8, bool, i64)> {
    let f = fields(oid)?;
    Some((f[5].as_bytes()[0], f[6] == "t", f[11].parse().unwrap_or(0)))
}

/// A built-in type's `typtype`: `b` base, `r` range, `m` multirange, `p`
/// pseudo and so on.
pub(crate) fn typtype(oid: i64) -> Option<u8> {
    fields(oid).map(|f| f[4].as_bytes()[0])
}

/// The row type of the built-in relation whose oid is `relid`.
pub(crate) fn row_type_of(relid: i64) -> Option<i64> {
    parsed().by_relid.get(&relid).copied()
}
