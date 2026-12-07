//! MySQL interval units that read digit groups with unit-specific fields.

use crate::ast::{Expr, Literal};

pub const CONSTRUCTOR: &str = "__spg_mysql_compound_interval";

/// A temporal CAST written directly beside a compound interval.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExplicitBaseCast {
    Date,
    Datetime,
}

impl ExplicitBaseCast {
    #[must_use]
    pub const fn type_name(self) -> &'static str {
        match self {
            Self::Date => "date",
            Self::Datetime => "datetime",
        }
    }
}

#[derive(Debug, Clone, Copy)]
enum Field {
    Year,
    Month,
    Day,
    Hour,
    Minute,
    Second,
    Fraction,
    Microsecond,
}

#[derive(Debug, Clone, Copy)]
pub struct CompoundUnit {
    name: &'static str,
    fields: &'static [Field],
}

impl CompoundUnit {
    pub fn find(name: &str) -> Option<Self> {
        use Field::{Day, Fraction, Hour, Microsecond, Minute, Month, Second, Year};
        const UNITS: &[CompoundUnit] = &[
            CompoundUnit {
                name: "microsecond",
                fields: &[Microsecond],
            },
            CompoundUnit {
                name: "year_month",
                fields: &[Year, Month],
            },
            CompoundUnit {
                name: "day_hour",
                fields: &[Day, Hour],
            },
            CompoundUnit {
                name: "day_minute",
                fields: &[Day, Hour, Minute],
            },
            CompoundUnit {
                name: "day_second",
                fields: &[Day, Hour, Minute, Second],
            },
            CompoundUnit {
                name: "day_microsecond",
                fields: &[Day, Hour, Minute, Second, Fraction],
            },
            CompoundUnit {
                name: "hour_minute",
                fields: &[Hour, Minute],
            },
            CompoundUnit {
                name: "hour_second",
                fields: &[Hour, Minute, Second],
            },
            CompoundUnit {
                name: "hour_microsecond",
                fields: &[Hour, Minute, Second, Fraction],
            },
            CompoundUnit {
                name: "minute_second",
                fields: &[Minute, Second],
            },
            CompoundUnit {
                name: "minute_microsecond",
                fields: &[Minute, Second, Fraction],
            },
            CompoundUnit {
                name: "second_microsecond",
                fields: &[Second, Fraction],
            },
        ];
        UNITS
            .iter()
            .copied()
            .find(|u| u.name.eq_ignore_ascii_case(name))
    }

    #[must_use]
    pub const fn name(self) -> &'static str {
        self.name
    }

    pub fn in_expr(expr: &Expr) -> Option<Self> {
        let Expr::FunctionCall { name, args, .. } = expr else {
            return None;
        };
        let [_, Expr::Literal(Literal::String(unit))] = args.as_slice() else {
            return None;
        };
        if name == CONSTRUCTOR {
            Self::find(unit)
        } else {
            None
        }
    }

    #[must_use]
    pub fn fsp(self) -> u8 {
        if matches!(
            self.fields.last(),
            Some(Field::Fraction | Field::Microsecond)
        ) {
            6
        } else {
            0
        }
    }

    #[must_use]
    pub fn has_clock(self) -> bool {
        !matches!(self.fields.last(), Some(Field::Month))
    }

    #[must_use]
    pub fn has_calendar(self) -> bool {
        matches!(self.fields.first(), Some(Field::Year | Field::Day))
    }

    /// Whether the quantity supplies more digit groups than the unit has fields.
    #[must_use]
    pub fn has_excess_fields(self, quantity: &str) -> bool {
        digit_groups(quantity).nth(self.fields.len()).is_some()
    }

    /// Whether a digit group assigned to an interval field exceeds the parser's integer range.
    #[must_use]
    pub fn has_overflowing_fields(self, quantity: &str) -> bool {
        digit_groups(quantity)
            .take(self.fields.len())
            .any(|digits| digits.parse::<i64>().is_err())
    }

    /// Abbreviated intervals omit the leading fields. Excess groups or arithmetic overflow give no interval.
    pub fn read(self, s: &str) -> Option<(i32, i32, i64)> {
        const SECOND: i64 = 1_000_000;
        let s = s.trim_start();
        let negative = s.starts_with('-');
        let mut groups = digit_groups(s);
        let (mut months, mut days, mut micros) = (0i64, 0i64, 0i64);
        for (field, digits) in self.fields.iter().rev().zip(&mut groups) {
            let n: i64 = digits.parse().ok()?;
            let signed = if negative { -n } else { n };
            let clock = match field {
                Field::Year => {
                    months = months.checked_add(signed.checked_mul(12)?)?;
                    continue;
                }
                Field::Month => {
                    months = signed;
                    continue;
                }
                Field::Day => {
                    days = signed;
                    continue;
                }
                Field::Hour => signed.checked_mul(3600 * SECOND)?,
                Field::Minute => signed.checked_mul(60 * SECOND)?,
                Field::Second => signed.checked_mul(SECOND)?,
                Field::Microsecond => signed,
                Field::Fraction => {
                    const SCALE: [i64; 7] = [1_000_000, 100_000, 10_000, 1_000, 100, 10, 1];
                    signed.checked_mul(SCALE[digits.len().min(6)])?
                }
            };
            micros = micros.checked_add(clock)?;
        }
        if groups.next().is_some() {
            return None;
        }
        Some((
            i32::try_from(months).ok()?,
            i32::try_from(days).ok()?,
            micros,
        ))
    }
}

fn digit_groups(s: &str) -> impl Iterator<Item = &str> {
    s.rsplit(|c: char| !c.is_ascii_digit())
        .filter(|p| !p.is_empty())
}
