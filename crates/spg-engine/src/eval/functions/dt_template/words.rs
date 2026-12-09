//! Template fields read as words: a month's name or roman numeral, and an era.

use alloc::string::String;

use super::{F, MONTHS, St, TemplateError, fmt_err, starts_with_ci};

/// The era `BC` / `AD` (`B.C.` / `A.D.` when `dotted`) at the input, in any case: whether it is
/// BC. Other text is PG's `invalid value`, naming the input up to the next blank; input that
/// ended before the field leaves the year as it is, as PG stops reading there.
pub(super) fn era(st: &mut St<'_>, dotted: bool, key: &str) -> Result<bool, TemplateError> {
    if st.ii >= st.inp.len() {
        return Ok(false);
    }
    let [ad, bc] = if dotted {
        ["A.D.", "B.C."]
    } else {
        ["AD", "BC"]
    };
    let is_bc = starts_with_ci(st.inp, st.ii, bc);
    if !is_bc && !starts_with_ci(st.inp, st.ii, ad) {
        return Err(no_match(st, key));
    }
    st.ii += bc.len();
    Ok(is_bc)
}

/// PG's refusal of a word field: the input up to the next blank, and the field as written.
pub(super) fn no_match(st: &St<'_>, key: &str) -> TemplateError {
    let word: String = st.inp[st.ii..]
        .iter()
        .take_while(|c| !c.is_whitespace())
        .collect();
    fmt_err(alloc::format!(
        "invalid value \"{word}\" for \"{key}\" DETAIL: The given value did not match any of the allowed values for this field."
    ))
}

/// A month by name, abbreviation or roman numeral.
pub(super) fn month_name(st: &mut St<'_>, f: F, key: &str) -> Result<u32, TemplateError> {
    let ii = st.ii;
    if f == F::Rm {
        const RM: [&str; 12] = [
            "XII", "XI", "X", "IX", "VIII", "VII", "VI", "V", "IV", "III", "II", "I",
        ];
        let m = RM
            .iter()
            .position(|r| starts_with_ci(st.inp, ii, r))
            .ok_or_else(|| no_match(st, key))?;
        st.ii += RM[m].len();
        return Ok(12 - m as u32);
    }
    let full = f == F::Month;
    let rest: String = st.inp[ii..].iter().collect::<String>().to_ascii_uppercase();
    let m = MONTHS
        .iter()
        .position(|name| {
            if full {
                rest.starts_with(name)
            } else {
                rest.len() >= 3
                    && name.starts_with(
                        &rest[..rest.char_indices().nth(3).map_or(rest.len(), |(i, _)| i)],
                    )
            }
        })
        .ok_or_else(|| no_match(st, key))?;
    st.ii += if full { MONTHS[m].len() } else { 3 };
    Ok(m as u32 + 1)
}
