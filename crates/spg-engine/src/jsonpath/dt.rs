//! `.datetime()`, `.date()`, `.time()`, `.time_tz()`, `.timestamp()`,
//! `.timestamp_tz()`: parsing through the shared datetime template reader,
//! the casts between the five types (with the `_tz` rules), comparison
//! and the ISO text PG gives datetime items in jsonb.

use alloc::string::String;
use core::cmp::Ordering;

use super::ast::{Item, Method, Node, TimeKind};
use super::err;
use super::exec::{Cx, Fail, Found, R, SessionZone};
use super::item::{Dt, DtKind, J};
use crate::eval::EvalError;
use crate::eval::functions::dt_template::{Parsed, parse_template};

const DAY: i64 = 86_400_000_000;

impl SessionZone for crate::eval::EvalContext<'_> {
    fn offset_secs(&self, utc_micros: i64) -> i32 {
        (self.session_tz_offset_at(utc_micros) / 1_000_000) as i32
    }

    fn to_utc(&self, local_micros: i64) -> i64 {
        self.session_localize(local_micros).unwrap_or(local_micros)
    }

    fn now(&self) -> i64 {
        self.clock.map_or(0, |f| f())
    }

    fn warn(&self, msg: String) {
        if let Some(engine) = self.engine {
            engine
                .eval_notices
                .lock()
                .push((crate::NoticeSeverity::Warning, msg));
        }
    }
}

// the ISO forms `.datetime()` and friends try, in PG's order
const ISO_FORMATS: &[&str] = &[
    "yyyy-mm-dd",
    "HH24:MI:SS.USTZ",
    "HH24:MI:SSTZ",
    "HH24:MI:SS.US",
    "HH24:MI:SS",
    "yyyy-mm-dd HH24:MI:SS.USTZ",
    "yyyy-mm-dd HH24:MI:SSTZ",
    "yyyy-mm-dd\"T\"HH24:MI:SS.USTZ",
    "yyyy-mm-dd\"T\"HH24:MI:SSTZ",
    "yyyy-mm-dd HH24:MI:SS.US",
    "yyyy-mm-dd HH24:MI:SS",
    "yyyy-mm-dd\"T\"HH24:MI:SS.US",
    "yyyy-mm-dd\"T\"HH24:MI:SS",
];

fn typed(p: &Parsed) -> Result<Dt, EvalError> {
    let tod = i64::from(p.hour) * 3_600_000_000
        + i64::from(p.minute) * 60_000_000
        + i64::from(p.second) * 1_000_000
        + i64::from(p.micros);
    let days = i64::from(crate::eval::days_from_civil(p.year, p.month, p.day));
    let tz = p.tz.unwrap_or(0);
    let (kind, v) = match (p.dated, p.timed, p.tz.is_some()) {
        (true, true, false) => (DtKind::Timestamp, days * DAY + tod),
        (true, true, true) => (
            DtKind::TimestampTz,
            days * DAY + tod - i64::from(tz) * 1_000_000,
        ),
        (true, false, false) => (DtKind::Date, days),
        (true, false, true) => return Err(err("22007", "datetime format is zoned but not timed")),
        (false, true, false) => (DtKind::Time, tod),
        (false, true, true) => (DtKind::TimeTz, tod),
        (false, false, _) => {
            return Err(err("22007", "datetime format is not dated and not timed"));
        }
    };
    Ok(Dt { kind, v, tz })
}

fn offset_text(tz: i32) -> String {
    let sign = if tz < 0 { '-' } else { '+' };
    let a = tz.unsigned_abs();
    let mut s = alloc::format!("{sign}{:02}:{:02}", a / 3600, (a / 60) % 60);
    if a % 60 != 0 {
        s.push_str(&alloc::format!(":{:02}", a % 60));
    }
    s
}

/// PG's XSD-style rendering of a datetime item
pub(crate) fn encode(d: &Dt) -> String {
    use crate::eval::{format_date, format_time, format_timestamp};
    match d.kind {
        DtKind::Date => format_date(d.v as i32),
        DtKind::Time => format_time(d.v),
        DtKind::TimeTz => format_time(d.v) + &offset_text(d.tz),
        DtKind::Timestamp => format_timestamp(d.v).replacen(' ', "T", 1),
        DtKind::TimestampTz => {
            format_timestamp(d.v + i64::from(d.tz) * 1_000_000).replacen(' ', "T", 1)
                + &offset_text(d.tz)
        }
    }
}

fn kind_name(k: DtKind) -> &'static str {
    match k {
        DtKind::Date => "date",
        DtKind::Time => "time",
        DtKind::TimeTz => "timetz",
        DtKind::Timestamp => "timestamp",
        DtKind::TimestampTz => "timestamptz",
    }
}

/// round microseconds to `p` fractional digits, half away from zero
fn round_micros(v: i64, p: i32) -> i64 {
    if !(0..6).contains(&p) {
        return v;
    }
    let unit = 10i64.pow((6 - p) as u32);
    let half = unit / 2;
    if v >= 0 {
        (v + half) / unit * unit
    } else {
        -((-v + half) / unit * unit)
    }
}

impl Cx<'_> {
    fn need_tz(&self, from: DtKind, to: &str) -> Result<(), Fail> {
        if self.use_tz {
            return Ok(());
        }
        Err(Fail::Hard(err(
            "0A000",
            alloc::format!(
                "cannot convert value from {} to {to} without time zone usage\nHINT:  Use *_tz() function for time zone support.",
                kind_name(from)
            ),
        )))
    }

    fn zone_offset(&self, utc: i64) -> i32 {
        self.zone.map_or(0, |z| z.offset_secs(utc))
    }

    fn zone_utc(&self, local: i64) -> i64 {
        self.zone.map_or(local, |z| z.to_utc(local))
    }

    fn now_offset(&self) -> i32 {
        self.zone.map_or(0, |z| z.offset_secs(z.now()))
    }

    pub(crate) fn datetime_method(&mut self, n: &Node, jb: &J, found: Found<'_>) -> R {
        let (name, template, kind, precision) = match &n.item {
            Item::Datetime(t) => ("datetime", t.as_deref(), None, None),
            Item::Method(Method::Date) => ("date", None, None, None),
            Item::Timed(k, p) => (k.name(), None, Some(*k), p.as_ref()),
            _ => unreachable!("not a datetime method"),
        };
        let J::Str(text) = jb else {
            return self.fail(err(
                "22031",
                alloc::format!("jsonpath item method .{name}() can only be applied to a string"),
            ));
        };
        let dt = match template {
            Some(t) => match parse_template(text, t, true)
                .map_err(|e| err(e.code, e.msg))
                .and_then(|p| typed(&p))
            {
                Ok(d) => d,
                Err(e) => return self.fail(e),
            },
            None => {
                let hit = ISO_FORMATS.iter().find_map(|f| {
                    parse_template(text, f, true)
                        .ok()
                        .and_then(|p| typed(&p).ok())
                });
                match hit {
                    Some(d) => d,
                    None => return self.fail(not_recognized(name, text, true)),
                }
            }
        };
        let precision = match precision {
            None => None,
            Some(p) => match p.to_i128().and_then(|v| i32::try_from(v).ok()) {
                Some(v) => Some(v),
                None => {
                    return self.fail(err(
                        "22031",
                        alloc::format!(
                            "time precision of jsonpath item method .{name}() is out of range for type integer"
                        ),
                    ));
                }
            },
        };
        let dt = match self.convert(dt, name, kind, &n.item, text)? {
            Ok(d) => d,
            Err(e) => return self.fail(e),
        };
        if let (Some(p), Some(z)) = (precision, self.zone)
            && p > 6
        {
            let ty = match dt.kind {
                DtKind::Time => alloc::format!("TIME({p})"),
                DtKind::TimeTz => alloc::format!("TIME({p}) WITH TIME ZONE"),
                DtKind::Timestamp => alloc::format!("TIMESTAMP({p})"),
                _ => alloc::format!("TIMESTAMP({p}) WITH TIME ZONE"),
            };
            z.warn(alloc::format!(
                "{ty} precision reduced to maximum allowed, 6"
            ));
        }
        let dt = match precision {
            Some(p) => Dt {
                v: round_micros(dt.v, p),
                ..dt
            },
            None => dt,
        };
        self.next(n, J::Dt(dt), found)
    }

    /// the cast each typed method applies; the inner error is a format
    /// mismatch, the outer one a missing time zone
    fn convert(
        &self,
        d: Dt,
        name: &str,
        kind: Option<TimeKind>,
        item: &Item,
        text: &str,
    ) -> Result<Result<Dt, EvalError>, Fail> {
        use DtKind as K;
        let bad = || Ok(Err(not_recognized(name, text, false)));
        let target = match (kind, item) {
            (Some(TimeKind::Time), _) => K::Time,
            (Some(TimeKind::TimeTz), _) => K::TimeTz,
            (Some(TimeKind::Timestamp), _) => K::Timestamp,
            (Some(TimeKind::TimestampTz), _) => K::TimestampTz,
            (None, Item::Method(Method::Date)) => K::Date,
            _ => return Ok(Ok(d)),
        };
        let mk = |kind, v, tz| Ok(Ok(Dt { kind, v, tz }));
        match (d.kind, target) {
            (a, b) if a == b => Ok(Ok(d)),
            (K::Timestamp, K::Date) => mk(K::Date, d.v.div_euclid(DAY), 0),
            (K::TimestampTz, K::Date) => {
                self.need_tz(d.kind, "date")?;
                mk(
                    K::Date,
                    (d.v + i64::from(self.zone_offset(d.v)) * 1_000_000).div_euclid(DAY),
                    0,
                )
            }
            (K::TimeTz, K::Time) => {
                self.need_tz(d.kind, "time")?;
                mk(K::Time, d.v, 0)
            }
            (K::Timestamp, K::Time) => mk(K::Time, d.v.rem_euclid(DAY), 0),
            (K::TimestampTz, K::Time) => {
                self.need_tz(d.kind, "time")?;
                mk(
                    K::Time,
                    (d.v + i64::from(self.zone_offset(d.v)) * 1_000_000).rem_euclid(DAY),
                    0,
                )
            }
            (K::Time, K::TimeTz) => {
                self.need_tz(d.kind, "timetz")?;
                mk(K::TimeTz, d.v, self.now_offset())
            }
            (K::TimestampTz, K::TimeTz) => {
                self.need_tz(d.kind, "timetz")?;
                let off = self.zone_offset(d.v);
                mk(
                    K::TimeTz,
                    (d.v + i64::from(off) * 1_000_000).rem_euclid(DAY),
                    off,
                )
            }
            (K::Date, K::Timestamp) => mk(K::Timestamp, d.v * DAY, 0),
            (K::TimestampTz, K::Timestamp) => {
                self.need_tz(d.kind, "timestamp")?;
                mk(
                    K::Timestamp,
                    d.v + i64::from(self.zone_offset(d.v)) * 1_000_000,
                    0,
                )
            }
            (K::Date | K::Timestamp, K::TimestampTz) => {
                self.need_tz(d.kind, "timestamptz")?;
                let local = if d.kind == K::Date { d.v * DAY } else { d.v };
                let utc = self.zone_utc(local);
                mk(K::TimestampTz, utc, self.zone_offset(utc))
            }
            _ => bad(),
        }
    }

    /// datetime comparison after PG's implicit casts; None = incomparable
    pub(crate) fn compare_datetime(&self, a: &Dt, b: &Dt) -> Result<Option<Ordering>, Fail> {
        use DtKind as K;
        let instant = |d: &Dt| -> i64 {
            match d.kind {
                K::Date => self.zone_utc(d.v * DAY),
                K::Timestamp => self.zone_utc(d.v),
                _ => d.v,
            }
        };
        let timetz_key = |d: &Dt| match d.kind {
            K::Time => (
                d.v - i64::from(self.now_offset()) * 1_000_000,
                -self.now_offset(),
            ),
            _ => (d.v - i64::from(d.tz) * 1_000_000, -d.tz),
        };
        Ok(Some(match (a.kind, b.kind) {
            (K::Date, K::Date)
            | (K::Time, K::Time)
            | (K::Timestamp, K::Timestamp)
            | (K::TimestampTz, K::TimestampTz) => a.v.cmp(&b.v),
            (K::Date, K::Timestamp) => (a.v * DAY).cmp(&b.v),
            (K::Timestamp, K::Date) => a.v.cmp(&(b.v * DAY)),
            (K::TimeTz, K::TimeTz) => timetz_key(a).cmp(&timetz_key(b)),
            (K::Time | K::TimeTz, K::Time | K::TimeTz) => {
                self.need_tz(K::Time, "timetz")?;
                timetz_key(a).cmp(&timetz_key(b))
            }
            (K::Date | K::Timestamp | K::TimestampTz, K::Date | K::Timestamp | K::TimestampTz) => {
                let plain = if a.kind == K::TimestampTz {
                    b.kind
                } else {
                    a.kind
                };
                self.need_tz(plain, "timestamptz")?;
                instant(a).cmp(&instant(b))
            }
            _ => return Ok(None),
        }))
    }
}

fn not_recognized(name: &str, text: &str, hint: bool) -> EvalError {
    let mut msg = alloc::format!("{name} format is not recognized: \"{text}\"");
    if hint && name == "datetime" {
        msg.push_str("\nHINT:  Use a datetime template argument to specify the input data format.");
    }
    err("22031", msg)
}
