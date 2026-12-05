//! A collation sort key built for a sort: in place when it is short, and
//! once per distinct short value a thread meets.
//!
//! A sort builds one key per row. Built as a `Vec` the key cost three
//! allocations and a copy (ICU's bytes, the punctuation level, the joined
//! key) before the sort kept it in place. ICU's own work, about 1,700
//! instructions a row for values like `aB12`, was the larger part, and a
//! column repeats its values: a key depends only on the collation and the
//! value, so a recent one is looked up instead.

use super::{Collated, libc_secondary, rules::write_variable_tiebreak};
use crate::orderby::CompactBytes;

/// The room a key is built in on the stack; a longer one takes the heap.
const ROOM: usize = 64;

/// A fresh [`Collated`]'s id; ids are never reused, so a remembered key
/// can never be read for another collation.
pub(super) fn next_id() -> u64 {
    static NEXT: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(1);
    NEXT.fetch_add(1, core::sync::atomic::Ordering::Relaxed)
}

impl Collated {
    /// The bytes of [`Collated::sort_key_of`], as a sort keeps them.
    pub(crate) fn order_key_of(&self, s: &str) -> Option<CompactBytes> {
        let c = self.collator.as_ref()?;
        #[cfg(feature = "std")]
        return memo::get(self.id, s, || self.build(c, s));
        #[cfg(not(feature = "std"))]
        self.build(c, s)
    }

    fn build(&self, c: &icu_collator::CollatorBorrowed<'_>, s: &str) -> Option<CompactBytes> {
        let plain = !self.libc || libc_secondary::secondary_view(s).is_none();
        // ICU's bytes, a NUL, the punctuation level (at most `s.len()`
        // bytes, none for an ICU collation), a NUL and `s` itself
        let level = if self.icu { 0 } else { s.len() };
        if plain && s.len() + level + 2 < ROOM {
            let mut buf = [0u8; ROOM];
            let room = ROOM - 2 - s.len() - level;
            if let Ok(n) = c.write_sort_key_to(s, &mut buf[..room]) {
                let mut at = n;
                let mut put = |b: &[u8]| {
                    buf[at..at + b.len()].copy_from_slice(b);
                    at += b.len();
                };
                put(&[0]);
                if !self.icu {
                    write_variable_tiebreak(s, &mut put);
                }
                put(&[0]);
                put(s.as_bytes());
                return Some(CompactBytes::from(&buf[..at]));
            }
        }
        self.sort_key_of(s).map(CompactBytes::from)
    }
}

/// The keys of the values a thread built most recently: two per set, the
/// set picked by a hash of the value, the older of the two replaced. Only
/// a value of at most 23 bytes whose key is in place is kept, so a lookup
/// and a store never allocate; the table is 2,048 × 56 bytes.
#[cfg(feature = "std")]
mod memo {
    extern crate std;

    use alloc::vec::Vec;
    use core::cell::RefCell;

    use crate::orderby::CompactBytes;

    const SETS: usize = 1024;
    const TEXT: usize = 23;

    #[derive(Clone)]
    struct Slot {
        /// the collation's id, 0 for an empty slot
        id: u64,
        len: u8,
        text: [u8; TEXT],
        key: CompactBytes,
    }

    std::thread_local! {
        static SLOTS: RefCell<Vec<Slot>> = const { RefCell::new(Vec::new()) };
    }

    fn hash(s: &[u8]) -> usize {
        let mut h = s.len() as u64;
        for chunk in s.chunks(8) {
            let mut w = [0u8; 8];
            w[..chunk.len()].copy_from_slice(chunk);
            h = (h.rotate_left(5) ^ u64::from_le_bytes(w)).wrapping_mul(0x517c_c1b7_2722_0a95);
        }
        (h >> 32) as usize % SETS * 2
    }

    /// The key of `s` under collation `id`, built by `build` when it is not kept.
    pub(super) fn get(
        id: u64,
        s: &str,
        build: impl FnOnce() -> Option<CompactBytes>,
    ) -> Option<CompactBytes> {
        let b = s.as_bytes();
        if b.len() > TEXT {
            return build();
        }
        SLOTS.with(|slots| {
            let mut slots = slots.borrow_mut();
            if slots.is_empty() {
                let empty = Slot {
                    id: 0,
                    len: 0,
                    text: [0; TEXT],
                    key: CompactBytes::from(&[][..]),
                };
                slots.resize(SETS * 2, empty);
            }
            let at = hash(b);
            let holds = |x: &Slot| x.id == id && &x.text[..usize::from(x.len)] == b;
            if holds(&slots[at]) {
                return Some(slots[at].key.clone());
            }
            if holds(&slots[at + 1]) {
                slots.swap(at, at + 1);
                return Some(slots[at].key.clone());
            }
            let key = build()?;
            if key.is_inline() {
                let mut text = [0; TEXT];
                text[..b.len()].copy_from_slice(b);
                slots[at + 1] = core::mem::replace(
                    &mut slots[at],
                    Slot {
                        id,
                        len: b.len() as u8,
                        text,
                        key: key.clone(),
                    },
                );
            }
            Some(key)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::Collated;
    use crate::orderby::CompactBytes;

    /// The key a sort gets is byte for byte the key `sort_key_of` builds,
    /// the first time and when it is remembered, for keys that fit the room
    /// and keys that do not, under ICU names (no punctuation level) and libc
    /// names; byte-wise names build none.
    #[test]
    fn it_is_the_same_key_as_sort_key_of() {
        let words = [
            "",
            "a",
            "B",
            "a-b12",
            "aB96",
            "_Z",
            "A B",
            "résumé",
            "e\u{301}",
            "1!é",
            "$!C",
            "O'Brien",
            "日本語",
            "x\u{200b}y",
        ];
        let long = "Lorem ipsum dolor sit amet, consectetur adipiscing";
        for name in [
            "en_US.UTF-8",
            "en-US-x-icu",
            "und-x-icu",
            "unicode",
            "de_DE.utf8",
            "sv_SE.utf8",
        ] {
            let c = Collated::resolve(name).expect("resolvable");
            for _ in 0..2 {
                for w in words.iter().copied().chain([long]) {
                    let want = c.sort_key_of(w).map(CompactBytes::from);
                    assert_eq!(c.order_key_of(w), want, "{name} {w:?}");
                }
            }
        }
        for name in ["C", "POSIX", "ucs_basic", "pg_c_utf8", "pg_unicode_fast"] {
            let c = Collated::resolve(name).expect("byte order");
            assert!(c.order_key_of("a").is_none(), "{name}");
        }
    }

    /// Two collations that key one value differently each get their own
    /// key, whichever asked first.
    #[test]
    fn a_remembered_key_is_its_own_collations() {
        let en = Collated::resolve("en_US.UTF-8").expect("resolvable");
        let sv = Collated::resolve("sv_SE.utf8").expect("resolvable");
        for w in ["z", "ä", "aa", "w", "v"] {
            assert_eq!(
                en.order_key_of(w),
                en.sort_key_of(w).map(CompactBytes::from)
            );
            assert_eq!(
                sv.order_key_of(w),
                sv.sort_key_of(w).map(CompactBytes::from)
            );
            assert_eq!(
                en.order_key_of(w),
                en.sort_key_of(w).map(CompactBytes::from)
            );
        }
        assert_ne!(en.order_key_of("ä"), sv.order_key_of("ä"));
        // one locale under libc and ICU rules: `_x` sorts after `a` under
        // the first and before it under the second
        let icu = Collated::resolve("en-US-x-icu").expect("resolvable");
        for _ in 0..2 {
            for c in [&en, &icu] {
                assert_eq!(
                    c.order_key_of("_x"),
                    c.sort_key_of("_x").map(CompactBytes::from)
                );
            }
        }
        assert!(en.order_key_of("_x") > en.order_key_of("a"));
        assert!(icu.order_key_of("_x") < icu.order_key_of("a"));
    }
}
