use super::{BRANCH, Segments};
use alloc::{sync::Arc, vec::Vec};

/// A tail holding `x` alone, with room for the rest of a leaf.
pub(super) fn fresh_tail<T>(x: T) -> Segments<T> {
    let mut seg = Vec::with_capacity(BRANCH);
    seg.push(x);
    alloc::vec![Arc::new(seg)]
}

/// `segs` and then `x`, as a tail of its own. Trailing segments no longer
/// than what follows them are joined, the way a binary counter carries:
/// single pushes leave at most log2(BRANCH) segments and copy 2.5 elements
/// each on average, where a segment per push leaves up to BRANCH.
pub(super) fn appended<T: Clone>(segs: &[Arc<Vec<T>>], x: T) -> Segments<T> {
    let (kept, last) = carried(segs, x, 0);
    let mut tail = Vec::with_capacity(kept + 1);
    tail.extend_from_slice(&segs[..kept]);
    tail.push(Arc::new(last));
    tail
}

/// Append `x` in place to a tail whose last segment is shared, leaving
/// `spare` room after it. An element that owns memory is never copied: a
/// row costs more to clone than the segments cost to walk.
pub(super) fn append_shared<T: Clone>(segs: &mut Segments<T>, x: T, spare: usize) {
    let (kept, last) = if core::mem::needs_drop::<T>() {
        let mut last = Vec::with_capacity(spare + 1);
        last.push(x);
        (segs.len(), last)
    } else {
        carried(segs, x, spare)
    };
    segs.truncate(kept);
    segs.push(Arc::new(last));
}

/// How many leading segments stay, and the segment that follows them: the
/// joined ones and `x`.
fn carried<T: Clone>(segs: &[Arc<Vec<T>>], x: T, spare: usize) -> (usize, Vec<T>) {
    let mut kept = segs.len();
    let mut joined = 1;
    while kept > 0 && segs[kept - 1].len() <= joined {
        kept -= 1;
        joined += segs[kept].len();
    }
    let mut last = Vec::with_capacity(joined + spare);
    for seg in &segs[kept..] {
        last.extend_from_slice(seg);
    }
    last.push(x);
    (kept, last)
}

#[cfg(test)]
mod tests {
    use super::super::PersistentVec;
    use super::*;
    use alloc::string::{String, ToString};
    use core::fmt::Debug;
    use core::sync::atomic::{AtomicUsize, Ordering};

    fn contents<T: Clone>(pv: &PersistentVec<T>) -> Vec<T> {
        (0..pv.len()).map(|i| pv[i].clone()).collect()
    }

    /// Two handles grow from one shared tail, across the leaf boundary; the
    /// old handle and every handle in between keep what they held.
    fn handles_stay_apart<T: Clone + PartialEq + Debug>(
        make: fn(usize) -> T,
        push: fn(&mut PersistentVec<T>, T),
    ) {
        for start in 0..=2 * BRANCH + 1 {
            let mut old = PersistentVec::new();
            for i in 0..start {
                push(&mut old, make(i));
            }
            let base: Vec<T> = (0..start).map(make).collect();
            let mut handles = [(old.clone(), base.clone()), (old.clone(), base.clone())];
            let mut kept = Vec::new();
            for step in 0..BRANCH + 2 {
                for (h, (pv, oracle)) in handles.iter_mut().enumerate() {
                    let x = make(1_000 * (h + 1) + step);
                    kept.push((pv.clone(), oracle.clone()));
                    push(pv, x.clone());
                    oracle.push(x);
                }
            }
            assert_eq!(contents(&old), base, "start {start}");
            for (pv, oracle) in handles.iter().chain(&kept) {
                assert_eq!(&contents(pv), oracle, "start {start}");
                assert!(pv.iter().eq(oracle.iter()), "start {start}");
            }
        }
    }

    #[test]
    fn handles_that_share_a_tail_stay_apart() {
        handles_stay_apart(|i| i, |pv, x| *pv = pv.push(x));
        handles_stay_apart(|i| i, PersistentVec::push_mut);
        handles_stay_apart::<String>(|i| i.to_string(), |pv, x| *pv = pv.push(x));
        handles_stay_apart::<String>(|i| i.to_string(), PersistentVec::push_mut);
    }

    #[test]
    fn single_pushes_leave_few_segments() {
        let mut pushed: PersistentVec<usize> = PersistentVec::new();
        let mut pushed_mut: PersistentVec<usize> = PersistentVec::new();
        for i in 0..4 * BRANCH {
            pushed = pushed.push(i);
            let snapshot = pushed_mut.clone();
            pushed_mut.push_mut(i);
            drop(snapshot);
            for pv in [&pushed, &pushed_mut] {
                assert!(pv.tail.len() <= 5, "{} segments at {i}", pv.tail.len());
            }
        }
    }

    static CLONES: AtomicUsize = AtomicUsize::new(0);

    struct Owning(#[allow(dead_code)] String);
    impl Clone for Owning {
        fn clone(&self) -> Self {
            CLONES.fetch_add(1, Ordering::Relaxed);
            Self(self.0.clone())
        }
    }

    /// One row per transaction: no row of the tail is copied, however many
    /// transactions filled it.
    #[test]
    fn push_mut_never_copies_an_element_that_owns_memory() {
        let mut pv: PersistentVec<Owning> = PersistentVec::new();
        for i in 0..BRANCH {
            let snapshot = pv.clone();
            pv.push_mut(Owning(i.to_string()));
            assert_eq!(snapshot.len(), i);
        }
        assert_eq!(CLONES.load(Ordering::Relaxed), 0);
    }
}
