//! The eight-lane main loop of pgvector's distance sums on the CPU's own
//! fused multiply-add. Lane `j` takes the elements `8k + j`, and each step
//! rounds once, as a fused multiply-add does: the sums are bit for bit
//! those of the same loop run one element at a time with an exact fma.

/// The eight lane sums over the whole eights of `a` and `b` (equal
/// lengths) of `(a[i] - b[i])²` with `diff`, of `a[i] · b[i]` without, or
/// `None` where this CPU cannot fuse.
#[must_use]
pub fn fused_lanes8(a: &[f32], b: &[f32], diff: bool) -> Option<[f32; 8]> {
    imp::lanes(a, b, diff)
}

#[cfg(target_arch = "aarch64")]
mod imp {
    use core::arch::aarch64::{vdupq_n_f32, vfmaq_f32, vld1q_f32, vst1q_f32, vsubq_f32};

    pub(super) fn lanes(a: &[f32], b: &[f32], diff: bool) -> Option<[f32; 8]> {
        let main = a.len().min(b.len()) / 8 * 8;
        let mut out = [0f32; 8];
        // SAFETY: NEON is part of every aarch64 target; each load reads four
        // elements starting below `main - 3`, inside both slices
        unsafe {
            let (mut lo, mut hi) = (vdupq_n_f32(0.0), vdupq_n_f32(0.0));
            for k in (0..main).step_by(8) {
                let (x0, y0) = (vld1q_f32(a.as_ptr().add(k)), vld1q_f32(b.as_ptr().add(k)));
                let (x1, y1) = (
                    vld1q_f32(a.as_ptr().add(k + 4)),
                    vld1q_f32(b.as_ptr().add(k + 4)),
                );
                if diff {
                    let (d0, d1) = (vsubq_f32(x0, y0), vsubq_f32(x1, y1));
                    lo = vfmaq_f32(lo, d0, d0);
                    hi = vfmaq_f32(hi, d1, d1);
                } else {
                    lo = vfmaq_f32(lo, x0, y0);
                    hi = vfmaq_f32(hi, x1, y1);
                }
            }
            vst1q_f32(out.as_mut_ptr(), lo);
            vst1q_f32(out.as_mut_ptr().add(4), hi);
        }
        Some(out)
    }
}

// the one other place this crate runs intrinsics, behind a runtime check
#[cfg(all(target_arch = "x86_64", feature = "std"))]
#[allow(unsafe_code)]
mod imp {
    use core::arch::x86_64::{
        _mm256_fmadd_ps, _mm256_loadu_ps, _mm256_setzero_ps, _mm256_storeu_ps, _mm256_sub_ps,
    };

    pub(super) fn lanes(a: &[f32], b: &[f32], diff: bool) -> Option<[f32; 8]> {
        if !(std::is_x86_feature_detected!("avx") && std::is_x86_feature_detected!("fma")) {
            return None;
        }
        // SAFETY: both features were detected just above
        Some(unsafe { fused(a, b, diff) })
    }

    #[target_feature(enable = "avx,fma")]
    unsafe fn fused(a: &[f32], b: &[f32], diff: bool) -> [f32; 8] {
        let main = a.len().min(b.len()) / 8 * 8;
        let mut out = [0f32; 8];
        // SAFETY: each load reads eight elements starting below `main - 7`,
        // inside both slices
        unsafe {
            let mut acc = _mm256_setzero_ps();
            for k in (0..main).step_by(8) {
                let (x, y) = (
                    _mm256_loadu_ps(a.as_ptr().add(k)),
                    _mm256_loadu_ps(b.as_ptr().add(k)),
                );
                acc = if diff {
                    let d = _mm256_sub_ps(x, y);
                    _mm256_fmadd_ps(d, d, acc)
                } else {
                    _mm256_fmadd_ps(x, y, acc)
                };
            }
            _mm256_storeu_ps(out.as_mut_ptr(), acc);
        }
        out
    }
}

#[cfg(not(any(target_arch = "aarch64", all(target_arch = "x86_64", feature = "std"))))]
mod imp {
    pub(super) fn lanes(_: &[f32], _: &[f32], _: bool) -> Option<[f32; 8]> {
        None
    }
}
