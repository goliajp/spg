//! The bounds of a range over an enum: they order as the enum declares its
//! labels, not as their text sorts, and a bound must be one of them.

use core::cmp::Ordering;

use super::with_declared;

/// The type numbered `n` when the range being compared is over an enum.
fn comparing() -> Option<u16> {
    #[cfg(feature = "std")]
    return match super::COMPARING.with(core::cell::Cell::get) {
        super::Mode::Labels(n) => Some(n),
        _ => None,
    };
    #[cfg(not(feature = "std"))]
    None
}

/// Where `label` stands among the labels of the range type numbered `n`.
fn position(n: u16, label: &str) -> Option<usize> {
    with_declared(n, |d| d.labels.iter().position(|l| l == label)).flatten()
}

/// The labels' order of two bounds, when the range being compared is over an enum.
pub(super) fn cmp(a: &str, b: &str) -> Option<Ordering> {
    let n = comparing()?;
    Some(position(n, a).cmp(&position(n, b)))
}

/// The sort key of a bound of a range over an enum: its label's place.
pub(super) fn key(a: &str) -> Option<crate::orderby::OrderKey> {
    position(comparing()?, a).map(|p| crate::orderby::OrderKey::Int(p as i128))
}

/// Whether `label` is one of the labels of the range type numbered `n`;
/// `None` when that type is not over an enum.
pub(crate) fn is_label(n: u16, label: &str) -> Option<bool> {
    with_declared(n, |d| {
        (!d.labels.is_empty()).then(|| d.labels.iter().any(|l| l == label))
    })
    .flatten()
}

/// The name of the enum the range type numbered `n` is over, as an error names it.
pub(crate) fn subtype_name(n: u16) -> Option<&'static str> {
    with_declared(n, |d| d.subtype_name).flatten()
}
