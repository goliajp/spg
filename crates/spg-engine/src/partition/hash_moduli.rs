//! Whether a new HASH partition fits beside its siblings. Moduli may mix
//! as long as each divides the next larger one, so that every modulus
//! splits the remainders of a smaller one evenly; two partitions overlap
//! when they claim the same remainder of the largest modulus.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

/// Why a new `(modulus, remainder)` cannot join its siblings.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum HashRefusal {
    /// PostgreSQL's DETAIL for a modulus out of line with its neighbours.
    NotAFactor(String),
    Overlaps(String),
}

/// Each sibling is `(name, modulus, remainder)`. The neighbours compared
/// are the sibling ordered just before the new one by (modulus,
/// remainder), and the one just after it.
pub(crate) fn check_new_hash(
    modulus: u32,
    remainder: u32,
    siblings: &[(String, u32, u32)],
) -> Option<HashRefusal> {
    let mut sorted: Vec<&(String, u32, u32)> = siblings.iter().collect();
    sorted.sort_by_key(|(_, m, r)| (*m, *r));
    let after = sorted.partition_point(|(_, m, r)| (*m, *r) <= (modulus, remainder));
    if let Some((name, m, _)) = after.checked_sub(1).map(|i| sorted[i])
        && modulus % m != 0
    {
        return Some(HashRefusal::NotAFactor(format!(
            "The new modulus {modulus} is not divisible by {m}, the modulus of existing \
             partition \"{name}\"."
        )));
    }
    if let Some((name, m, _)) = sorted.get(after)
        && m % modulus != 0
    {
        return Some(HashRefusal::NotAFactor(format!(
            "The new modulus {modulus} is not a factor of {m}, the modulus of existing \
             partition \"{name}\"."
        )));
    }
    // every sibling's remainders spread over the largest modulus there is
    let largest = siblings.iter().map(|(_, m, _)| *m).max()?;
    let claimed = |slot: u32| {
        siblings
            .iter()
            .find(|(_, m, r)| slot % m == *r)
            .map(|(name, ..)| name)
    };
    let slots: Vec<u32> = if modulus <= largest {
        (remainder..largest).step_by(modulus as usize).collect()
    } else {
        alloc::vec![remainder % largest]
    };
    slots
        .into_iter()
        .find_map(claimed)
        .map(|name| HashRefusal::Overlaps(name.clone()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sibs(list: &[(&str, u32, u32)]) -> Vec<(String, u32, u32)> {
        list.iter()
            .map(|(n, m, r)| (String::from(*n), *m, *r))
            .collect()
    }

    #[test]
    fn a_modulus_must_divide_and_be_divided_by_its_neighbours() {
        let s = sibs(&[("h0", 2, 0), ("h1", 4, 1), ("h3", 8, 3)]);
        assert!(check_new_hash(8, 7, &s).is_none());
        assert!(check_new_hash(16, 15, &s).is_none());
        let refused = |m, r| check_new_hash(m, r, &s);
        assert_eq!(
            refused(3, 0),
            Some(HashRefusal::NotAFactor(String::from(
                "The new modulus 3 is not divisible by 2, the modulus of existing partition \"h0\"."
            )))
        );
        assert_eq!(
            refused(6, 1),
            Some(HashRefusal::NotAFactor(String::from(
                "The new modulus 6 is not divisible by 4, the modulus of existing partition \"h1\"."
            )))
        );
        let s = sibs(&[("hd", 8, 5), ("he", 8, 2)]);
        assert_eq!(
            check_new_hash(3, 0, &s),
            Some(HashRefusal::NotAFactor(String::from(
                "The new modulus 3 is not a factor of 8, the modulus of existing partition \"he\"."
            )))
        );
    }

    #[test]
    fn an_overlap_names_the_first_claimed_remainder_of_the_largest_modulus() {
        let s = sibs(&[("ha", 4, 3), ("hb", 8, 1)]);
        let over = |m, r| check_new_hash(m, r, &s);
        assert_eq!(over(2, 1), Some(HashRefusal::Overlaps("hb".into())));
        assert_eq!(over(1, 0), Some(HashRefusal::Overlaps("hb".into())));
        assert_eq!(over(16, 9), Some(HashRefusal::Overlaps("hb".into())));
        assert_eq!(over(16, 7), Some(HashRefusal::Overlaps("ha".into())));
        assert_eq!(over(8, 5), None);
    }
}
