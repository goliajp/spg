//! The type modifier of `interval`: which fields it keeps (`YEAR`,
//! `HOUR TO MINUTE`, …) and the precision of its seconds, as PostgreSQL
//! 18.6 defines them. A value of a qualified interval has every field below
//! the last one cleared and its seconds rounded, and a bare number given to
//! one is read in its last field (`'5'::interval minute` is five minutes).

use alloc::format;
use alloc::string::String;

/// The fields an interval keeps, by its first and last.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum IntervalFields {
    Year,
    Month,
    Day,
    Hour,
    Minute,
    Second,
    YearToMonth,
    DayToHour,
    DayToMinute,
    DayToSecond,
    HourToMinute,
    HourToSecond,
    MinuteToSecond,
}

/// One of the six field words.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Field {
    Year,
    Month,
    Day,
    Hour,
    Minute,
    Second,
}

impl Field {
    /// The field a word names.
    #[must_use]
    pub fn named(word: &str) -> Option<Self> {
        Some(match word.to_ascii_lowercase().as_str() {
            "year" => Self::Year,
            "month" => Self::Month,
            "day" => Self::Day,
            "hour" => Self::Hour,
            "minute" => Self::Minute,
            "second" => Self::Second,
            _ => return None,
        })
    }
}

const ALL: [IntervalFields; 13] = [
    IntervalFields::Year,
    IntervalFields::Month,
    IntervalFields::Day,
    IntervalFields::Hour,
    IntervalFields::Minute,
    IntervalFields::Second,
    IntervalFields::YearToMonth,
    IntervalFields::DayToHour,
    IntervalFields::DayToMinute,
    IntervalFields::DayToSecond,
    IntervalFields::HourToMinute,
    IntervalFields::HourToSecond,
    IntervalFields::MinuteToSecond,
];

impl IntervalFields {
    /// The fields PostgreSQL's range `mask` names; `None` for a mask no field list makes.
    pub(crate) fn from_mask(mask: u32) -> Option<Self> {
        ALL.into_iter().find(|f| f.mask() == mask)
    }

    /// `first [TO last]`, or `None` for a pair the standard does not allow
    /// (`HOUR TO DAY`, `YEAR TO DAY`).
    #[must_use]
    pub fn of(first: Field, last: Option<Field>) -> Option<Self> {
        use Field as F;
        Some(match (first, last) {
            (F::Year, None) => Self::Year,
            (F::Month, None) => Self::Month,
            (F::Day, None) => Self::Day,
            (F::Hour, None) => Self::Hour,
            (F::Minute, None) => Self::Minute,
            (F::Second, None) => Self::Second,
            (F::Year, Some(F::Month)) => Self::YearToMonth,
            (F::Day, Some(F::Hour)) => Self::DayToHour,
            (F::Day, Some(F::Minute)) => Self::DayToMinute,
            (F::Day, Some(F::Second)) => Self::DayToSecond,
            (F::Hour, Some(F::Minute)) => Self::HourToMinute,
            (F::Hour, Some(F::Second)) => Self::HourToSecond,
            (F::Minute, Some(F::Second)) => Self::MinuteToSecond,
            _ => return None,
        })
    }

    /// As SQL writes it, upper case (`HOUR TO MINUTE`).
    #[must_use]
    pub fn sql(self) -> &'static str {
        match self {
            Self::Year => "YEAR",
            Self::Month => "MONTH",
            Self::Day => "DAY",
            Self::Hour => "HOUR",
            Self::Minute => "MINUTE",
            Self::Second => "SECOND",
            Self::YearToMonth => "YEAR TO MONTH",
            Self::DayToHour => "DAY TO HOUR",
            Self::DayToMinute => "DAY TO MINUTE",
            Self::DayToSecond => "DAY TO SECOND",
            Self::HourToMinute => "HOUR TO MINUTE",
            Self::HourToSecond => "HOUR TO SECOND",
            Self::MinuteToSecond => "MINUTE TO SECOND",
        }
    }

    /// A stable number for storage.
    #[must_use]
    pub fn code(self) -> u8 {
        ALL.iter().position(|f| *f == self).map_or(0, |i| i as u8)
    }

    /// The fields a stored number stands for.
    #[must_use]
    pub fn from_code(code: u8) -> Option<Self> {
        ALL.get(usize::from(code)).copied()
    }

    /// The last field, the one a bare number is read in.
    #[must_use]
    pub fn last(self) -> Field {
        match self {
            Self::Year => Field::Year,
            Self::Month | Self::YearToMonth => Field::Month,
            Self::Day => Field::Day,
            Self::Hour | Self::DayToHour => Field::Hour,
            Self::Minute | Self::DayToMinute | Self::HourToMinute => Field::Minute,
            Self::Second | Self::DayToSecond | Self::HourToSecond | Self::MinuteToSecond => {
                Field::Second
            }
        }
    }

    /// PostgreSQL's range mask (MONTH 1, YEAR 2, DAY 3, HOUR 10, MINUTE 11,
    /// SECOND 12).
    #[must_use]
    pub fn mask(self) -> u32 {
        let bit = |f: Field| match f {
            Field::Month => 1 << 1,
            Field::Year => 1 << 2,
            Field::Day => 1 << 3,
            Field::Hour => 1 << 10,
            Field::Minute => 1 << 11,
            Field::Second => 1 << 12,
        };
        let span: &[Field] = match self {
            Self::Year => &[Field::Year],
            Self::Month => &[Field::Month],
            Self::Day => &[Field::Day],
            Self::Hour => &[Field::Hour],
            Self::Minute => &[Field::Minute],
            Self::Second => &[Field::Second],
            Self::YearToMonth => &[Field::Year, Field::Month],
            Self::DayToHour => &[Field::Day, Field::Hour],
            Self::DayToMinute => &[Field::Day, Field::Hour, Field::Minute],
            Self::DayToSecond => &[Field::Day, Field::Hour, Field::Minute, Field::Second],
            Self::HourToMinute => &[Field::Hour, Field::Minute],
            Self::HourToSecond => &[Field::Hour, Field::Minute, Field::Second],
            Self::MinuteToSecond => &[Field::Minute, Field::Second],
        };
        span.iter().map(|f| bit(*f)).sum()
    }
}

const FULL_RANGE: u32 = 0x7FFF;
const FULL_PRECISION: u32 = 0xFFFF;

/// An interval's whole type modifier.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct IntervalTypmod {
    pub fields: Option<IntervalFields>,
    pub precision: Option<u8>,
}

impl IntervalTypmod {
    /// Whether it modifies anything.
    #[must_use]
    pub fn is_some(self) -> bool {
        self.fields.is_some() || self.precision.is_some()
    }

    /// PostgreSQL's packed `atttypmod`, `-1` for a bare interval.
    #[must_use]
    pub fn typmod(self) -> i32 {
        if !self.is_some() {
            return -1;
        }
        let range = self.fields.map_or(FULL_RANGE, IntervalFields::mask);
        let precision = self.precision.map_or(FULL_PRECISION, u32::from);
        i32::try_from((range << 16) | precision).unwrap_or(-1)
    }

    /// The modifier a packed `atttypmod` stands for; `None` for one
    /// PostgreSQL would call invalid.
    #[must_use]
    pub fn from_typmod(typmod: i32) -> Option<Self> {
        if typmod < 0 {
            return Some(Self::default());
        }
        let t = u32::try_from(typmod).ok()?;
        let (range, precision) = (t >> 16, t & 0xFFFF);
        let fields = match range {
            FULL_RANGE => None,
            r => Some(*ALL.iter().find(|f| f.mask() == r)?),
        };
        let precision = match precision {
            FULL_PRECISION => None,
            p if p <= 6 => Some(p as u8),
            _ => return None,
        };
        Some(Self { fields, precision })
    }

    /// The type's name as PostgreSQL's `format_type` writes it
    /// (`interval(2)`, `interval hour to minute`, `interval second(3)`).
    #[must_use]
    pub fn type_name(self) -> String {
        let mut s = String::from("interval");
        if let Some(f) = self.fields {
            s.push(' ');
            s.push_str(&f.sql().to_ascii_lowercase());
        }
        if let Some(p) = self.precision {
            s.push_str(&format!("({p})"));
        }
        s
    }

    /// The modifier a type name written by [`Self::type_name`] carries;
    /// `None` when the name is not an interval's.
    #[must_use]
    pub fn from_type_name(name: &str) -> Option<Self> {
        let rest = name.trim().to_ascii_lowercase();
        let rest = rest.strip_prefix("interval")?;
        let (words, precision) = match rest.trim().split_once('(') {
            Some((w, p)) => (
                String::from(w),
                Some(p.trim_end_matches(')').trim().parse::<u8>().ok()?.min(6)),
            ),
            None => (String::from(rest), None),
        };
        let mut it = words.split_whitespace();
        let fields = match it.next() {
            None => None,
            Some(first) => {
                let first = Field::named(first)?;
                let last = match (it.next(), it.next()) {
                    (None, _) => None,
                    (Some("to"), Some(l)) => Some(Field::named(l)?),
                    _ => return None,
                };
                Some(IntervalFields::of(first, last)?)
            }
        };
        if it.next().is_some() {
            return None;
        }
        Some(Self { fields, precision })
    }

    /// `text` read as a value of this type: a bare number in the last
    /// field, `'1 2'` as days and hours under DAY TO HOUR, `'1:30'` as
    /// minutes and seconds under MINUTE TO SECOND, and otherwise as any
    /// interval; then
    /// [`Self::adjust`]ed. `(months, days, micros)`.
    #[must_use]
    pub fn read(self, text: &str) -> Option<(i32, i32, i64)> {
        self.read_with(text, crate::parser::parse_interval_text)
    }

    /// [`Self::read`] as a release before 9.2.0 read it, seconds' digits past the sixth cut.
    #[must_use]
    pub fn read_before_920(self, text: &str) -> Option<(i32, i32, i64)> {
        self.read_with(text, crate::parser::parse_interval_text_before_920)
    }

    pub(crate) fn read_with(
        self,
        text: &str,
        plain: fn(&str) -> Option<(i32, i32, i64)>,
    ) -> Option<(i32, i32, i64)> {
        let read = match self.fields {
            Some(f) => qualified(text.trim(), f),
            None => None,
        };
        let v = match read {
            Some(v) => v,
            None => plain(text)?,
        };
        Some(self.adjust(v))
    }

    /// Clear the fields below the last one and round the seconds to the
    /// precision, half away from zero.
    #[must_use]
    pub fn adjust(self, (months, days, micros): (i32, i32, i64)) -> (i32, i32, i64) {
        const HOUR: i64 = 3_600_000_000;
        const MINUTE: i64 = 60_000_000;
        let (mut m, mut d, mut us) = (months, days, micros);
        if let Some(f) = self.fields {
            match f {
                IntervalFields::Year => (m, d, us) = ((m / 12) * 12, 0, 0),
                IntervalFields::Month | IntervalFields::YearToMonth => (d, us) = (0, 0),
                IntervalFields::Day => us = 0,
                IntervalFields::Hour | IntervalFields::DayToHour => us = (us / HOUR) * HOUR,
                IntervalFields::Minute
                | IntervalFields::DayToMinute
                | IntervalFields::HourToMinute => us = (us / MINUTE) * MINUTE,
                _ => {}
            }
        }
        if let Some(p) = self.precision
            && p < 6
        {
            let factor = 10i64.pow(6 - u32::from(p));
            let half = factor / 2;
            us = if us >= 0 {
                ((us + half) / factor) * factor
            } else {
                -(((-us + half) / factor) * factor)
            };
        }
        (m, d, us)
    }
}

/// PostgreSQL's error for interval text that does not read: a `Y-M` form
/// whose month is past 11 is out of range, anything else bad syntax.
#[must_use]
pub fn input_error(text: &str) -> String {
    let t = text.trim();
    let body = t.strip_prefix('-').unwrap_or(t);
    let past_a_year = !t.contains(char::is_whitespace)
        && body.split_once('-').is_some_and(|(y, m)| {
            y.parse::<u32>().is_ok() && m.parse::<u32>().is_ok_and(|m| m > 11)
        });
    if past_a_year {
        format!("interval field value out of range: \"{text}\"")
    } else {
        format!("invalid input syntax for type interval: \"{text}\"")
    }
}

/// The forms a field qualifier reads differently from a bare interval.
fn qualified(t: &str, f: IntervalFields) -> Option<(i32, i32, i64)> {
    if let Ok(n) = t.parse::<f64>() {
        return in_field(n, f.last());
    }
    match f {
        IntervalFields::DayToHour => {
            let mut it = t.split_whitespace();
            let (d, h) = (
                it.next()?.parse::<i32>().ok()?,
                it.next()?.parse::<i64>().ok()?,
            );
            if it.next().is_some() {
                return None;
            }
            Some((0, d, h.checked_mul(3_600_000_000)?))
        }
        IntervalFields::MinuteToSecond if t.matches(':').count() == 1 => {
            let (neg, body) = match t.strip_prefix('-') {
                Some(r) => (true, r),
                None => (false, t),
            };
            let (m, s) = body.split_once(':')?;
            let m = m.trim().parse::<i64>().ok()?;
            let s = s.trim().parse::<f64>().ok()?;
            let us = m.checked_mul(60_000_000)? + round_micros(s * 1_000_000.0);
            Some((0, 0, if neg { -us } else { us }))
        }
        _ => None,
    }
}

/// A number given in one field, its fraction carried down: a year's into
/// months, a month's into days of 30, a day's into its microseconds.
fn in_field(n: f64, field: Field) -> Option<(i32, i32, i64)> {
    #[allow(clippy::cast_possible_truncation)]
    let whole = |x: f64| x as i64;
    let int = |x: f64| i32::try_from(whole(x)).ok();
    Some(match field {
        Field::Year => (int(n * 12.0)?, 0, 0),
        Field::Month => {
            let days = (n - whole(n) as f64) * 30.0;
            let micros = round_micros((days - whole(days) as f64) * 86_400_000_000.0);
            (int(n)?, int(days)?, micros)
        }
        Field::Day => (
            0,
            int(n)?,
            round_micros((n - whole(n) as f64) * 86_400_000_000.0),
        ),
        Field::Hour => (0, 0, round_micros(n * 3_600_000_000.0)),
        Field::Minute => (0, 0, round_micros(n * 60_000_000.0)),
        Field::Second => (0, 0, round_micros(n * 1_000_000.0)),
    })
}

#[allow(clippy::cast_possible_truncation)]
fn round_micros(x: f64) -> i64 {
    if x >= 0.0 {
        (x + 0.5) as i64
    } else {
        (x - 0.5) as i64
    }
}
