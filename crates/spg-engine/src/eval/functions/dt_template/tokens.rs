//! The template tokens `to_date` and `to_timestamp` read, and the month names.

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum F {
    Iyyy,
    Iw,
    Id,
    Rm,
    J,
    Yyyy,
    Yyy,
    Yy,
    Cc,
    Month,
    Mon,
    Mm,
    Ddd,
    Ww,
    Dd,
    Hh24,
    Hh12,
    Hh,
    Mi,
    Sssss,
    Ssss,
    Ss,
    Us,
    Ms,
    Ff(u8),
    AmDots,
    Am,
    /// `BC` / `AD` and their dotted spellings, whose width is the text's
    Era(u8),
    Tzh,
    Tzm,
    Tz,
    Of,
    /// `FX`, which reads nothing
    Fx,
}

// longest first, so a shorter token never shadows a longer one
const TOKENS: &[(&str, F, u8)] = &[
    ("IYYY", F::Iyyy, 4),
    ("IW", F::Iw, 2),
    ("ID", F::Id, 1),
    ("RM", F::Rm, 0),
    ("J", F::J, 7),
    ("YYYY", F::Yyyy, 4),
    ("YYY", F::Yyy, 3),
    ("YY", F::Yy, 2),
    ("CC", F::Cc, 2),
    ("MONTH", F::Month, 0),
    ("MON", F::Mon, 0),
    ("MM", F::Mm, 2),
    ("DDD", F::Ddd, 3),
    ("WW", F::Ww, 2),
    ("DD", F::Dd, 2),
    ("HH24", F::Hh24, 2),
    ("HH12", F::Hh12, 2),
    ("HH", F::Hh, 2),
    ("MI", F::Mi, 2),
    ("SSSSS", F::Sssss, 5),
    ("SSSS", F::Ssss, 5),
    ("SS", F::Ss, 2),
    ("US", F::Us, 6),
    ("MS", F::Ms, 3),
    ("FF1", F::Ff(1), 1),
    ("FF2", F::Ff(2), 2),
    ("FF3", F::Ff(3), 3),
    ("FF4", F::Ff(4), 4),
    ("FF5", F::Ff(5), 5),
    ("FF6", F::Ff(6), 6),
    ("B.C.", F::Era(4), 0),
    ("A.D.", F::Era(4), 0),
    ("BC", F::Era(2), 0),
    ("AD", F::Era(2), 0),
    ("A.M.", F::AmDots, 0),
    ("P.M.", F::AmDots, 0),
    ("AM", F::Am, 0),
    ("PM", F::Am, 0),
    ("TZH", F::Tzh, 2),
    ("TZM", F::Tzm, 2),
    ("TZ", F::Tz, 0),
    ("OF", F::Of, 0),
    ("FX", F::Fx, 0),
];

pub(crate) const MONTHS: [&str; 12] = [
    "JANUARY",
    "FEBRUARY",
    "MARCH",
    "APRIL",
    "MAY",
    "JUNE",
    "JULY",
    "AUGUST",
    "SEPTEMBER",
    "OCTOBER",
    "NOVEMBER",
    "DECEMBER",
];

pub(crate) fn starts_with_ci(hay: &[char], pos: usize, needle: &str) -> bool {
    needle
        .chars()
        .enumerate()
        .all(|(k, c)| hay.get(pos + k).is_some_and(|h| h.eq_ignore_ascii_case(&c)))
}

pub(super) fn token_at(fmt: &[char], fi: usize) -> Option<(F, u8, usize)> {
    // a statement a release before 9.2.0 logged read an era as plain text and a token in any case
    let older = crate::replay_mode::older_release();
    TOKENS
        .iter()
        .filter(|(_, f, _)| !(older && matches!(f, F::Era(_) | F::Fx)))
        .find(|(name, f, _)| {
            if older {
                starts_with_ci(fmt, fi, name)
            } else {
                spelled(fmt, fi, name, matches!(f, F::Month | F::Mon))
            }
        })
        .map(|(name, f, w)| (*f, *w, name.len()))
}

/// Whether the template spells `name` at `fi` as PG knows it: all upper case, all lower case,
/// or capitalized when `titled` (`Bc` and `Pm` are literal text, `Month` a token)
fn spelled(fmt: &[char], fi: usize, name: &str, titled: bool) -> bool {
    let Some(at) = fmt.get(fi..fi + name.len()) else {
        return false;
    };
    let upper = at.iter().zip(name.chars()).all(|(c, n)| *c == n);
    let lower = at
        .iter()
        .zip(name.chars())
        .all(|(c, n)| *c == n.to_ascii_lowercase());
    let title = titled
        && at[0] == name.chars().next().unwrap_or(' ')
        && at[1..]
            .iter()
            .zip(name.chars().skip(1))
            .all(|(c, n)| *c == n.to_ascii_lowercase());
    upper || lower || title
}

/// A `FM` or `TM` prefix at `fi` (`fm`, `tm` too): whether it is `FM`
pub(super) fn prefix_at(fmt: &[char], fi: usize) -> Option<bool> {
    let at = fmt.get(fi..fi + 2)?;
    match at {
        ['F', 'M'] | ['f', 'm'] => Some(true),
        ['T', 'M'] | ['t', 'm'] => Some(false),
        _ => None,
    }
}

pub(super) fn is_digit_field(f: F) -> bool {
    !matches!(
        f,
        F::Rm | F::Month | F::Mon | F::AmDots | F::Am | F::Era(_) | F::Tz | F::Of | F::Fx
    )
}
