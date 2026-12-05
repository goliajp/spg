//! A byte sort key that keeps a short key in place.
//!
//! A collation key of a short string, a uuid or a macaddr fits in 22
//! bytes. Held in a `Vec`, every comparison in a sort followed a pointer
//! to the key, and a record's key, already an array, followed two.

use alloc::boxed::Box;
use alloc::vec::Vec;
use core::cmp::Ordering;
use core::ops::Deref;

const INLINE: usize = 22;

/// Bytes ordered as bytes, inline up to 22 of them; 24 bytes in all, so
/// `OrderKey` stays 32.
#[derive(Clone)]
pub(crate) enum CompactBytes {
    Inline(u8, [u8; INLINE]),
    Heap(Box<[u8]>),
}

impl From<&[u8]> for CompactBytes {
    fn from(b: &[u8]) -> Self {
        if b.len() <= INLINE {
            let mut buf = [0u8; INLINE];
            buf[..b.len()].copy_from_slice(b);
            Self::Inline(b.len() as u8, buf)
        } else {
            Self::Heap(b.into())
        }
    }
}

impl From<Vec<u8>> for CompactBytes {
    fn from(v: Vec<u8>) -> Self {
        if v.len() <= INLINE {
            Self::from(v.as_slice())
        } else {
            Self::Heap(v.into_boxed_slice())
        }
    }
}

impl CompactBytes {
    pub(crate) const fn is_inline(&self) -> bool {
        matches!(self, Self::Inline(..))
    }
}

impl Deref for CompactBytes {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        match self {
            Self::Inline(n, buf) => &buf[..*n as usize],
            Self::Heap(b) => b,
        }
    }
}

impl PartialEq for CompactBytes {
    fn eq(&self, other: &Self) -> bool {
        **self == **other
    }
}

impl Eq for CompactBytes {}

impl PartialOrd for CompactBytes {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for CompactBytes {
    fn cmp(&self, other: &Self) -> Ordering {
        (**self).cmp(&**other)
    }
}

impl core::fmt::Debug for CompactBytes {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        core::fmt::Debug::fmt(&**self, f)
    }
}

#[cfg(test)]
mod tests {
    use super::CompactBytes;
    use alloc::vec;
    use alloc::vec::Vec;

    #[test]
    fn it_stays_24_bytes() {
        assert_eq!(core::mem::size_of::<CompactBytes>(), 24);
    }

    /// Short and long keys, and one of each, order as their bytes.
    #[test]
    fn it_orders_as_the_bytes_across_both_forms() {
        let keys: Vec<Vec<u8>> = vec![
            vec![],
            vec![0],
            vec![0, 0],
            vec![1; 22],
            vec![1; 23],
            [vec![1; 22], vec![0]].concat(),
            vec![2],
            vec![255; 40],
        ];
        for a in &keys {
            for b in &keys {
                let (x, y) = (
                    CompactBytes::from(a.clone()),
                    CompactBytes::from(b.as_slice()),
                );
                assert_eq!(x.cmp(&y), a.cmp(b), "{a:?} vs {b:?}");
                assert_eq!(&*x, a.as_slice());
            }
        }
    }
}
