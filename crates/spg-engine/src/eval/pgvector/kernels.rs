//! The sums behind pgvector's distances, added in the order its x86-64
//! build adds them on a CPU with FMA, so a distance prints the digits
//! PostgreSQL prints. The compiler vectorises pgvector's loops, and
//! float addition is not associative: the lanes and the order the lanes
//! are folded in decide the last bits. Each order here was matched
//! against PG 18 with pgvector 0.8.7 over vectors of 1 to 1000
//! dimensions.

/// `acc + x * y` rounded once to f32, as a fused multiply-add rounds it.
pub(super) fn fma(acc: f32, x: f32, y: f32) -> f32 {
    // the product of two f32 is exact in f64; the sum may not be, and its
    // error decides a tie on narrowing, so round to odd first
    let (a, p) = (f64::from(acc), f64::from(x) * f64::from(y));
    let s = a + p;
    let bp = s - a;
    let e = (a - (s - bp)) + (p - bp);
    let bits = s.to_bits();
    let s = if e != 0.0 && s.is_finite() && bits & 1 == 0 {
        f64::from_bits(if (e > 0.0) == (s > 0.0) {
            bits + 1
        } else {
            bits - 1
        })
    } else {
        s
    };
    #[allow(clippy::cast_possible_truncation)]
    let narrowed = s as f32;
    narrowed
}

/// The sum of `term(acc, i)` over `0..n` in eight lanes, folded to four
/// and then halved twice; with `quads`, a four-lane pass over what the
/// eight lanes leave runs on the folded four first. The rest is added
/// one at a time.
fn lanes(n: usize, quads: bool, mut term: impl FnMut(f32, usize) -> f32) -> f32 {
    let main = n / 8 * 8;
    let mut v = [0f32; 8];
    for i in 0..main {
        v[i % 8] = term(v[i % 8], i);
    }
    let mut w = [v[0] + v[4], v[1] + v[5], v[2] + v[6], v[3] + v[7]];
    let end = if quads {
        main + (n - main) / 4 * 4
    } else {
        main
    };
    for i in main..end {
        w[i % 4] = term(w[i % 4], i);
    }
    let mut r = (w[0] + w[2]) + (w[1] + w[3]);
    for i in end..n {
        r = term(r, i);
    }
    r
}

/// How the sums of one element type are laid out: a vector's loops run
/// eight lanes and then four, a halfvec's eight and then one at a time.
#[derive(Clone, Copy)]
pub(super) enum Layout {
    Vector,
    Half,
}

impl Layout {
    fn sum(self, n: usize, term: impl FnMut(f32, usize) -> f32) -> f32 {
        lanes(n, matches!(self, Self::Vector), term)
    }

    /// The squared Euclidean distance.
    pub(super) fn l2_squared(self, a: &[f32], b: &[f32]) -> f32 {
        self.sum(a.len(), |s, i| {
            let d = a[i] - b[i];
            fma(s, d, d)
        })
    }

    /// The dot product.
    pub(super) fn dot(self, a: &[f32], b: &[f32]) -> f32 {
        self.sum(a.len(), |s, i| fma(s, a[i], b[i]))
    }

    /// One minus the cosine of the angle, NaN for a zero vector.
    pub(super) fn cosine(self, a: &[f32], b: &[f32]) -> f64 {
        let dot = f64::from(self.dot(a, b));
        let na = f64::from(self.dot(a, a));
        let nb = f64::from(self.dot(b, b));
        // NaN, of a zero vector, stays NaN through the clamp
        1.0 - (dot / libm::sqrt(na * nb)).clamp(-1.0, 1.0)
    }

    /// The taxicab distance.
    pub(super) fn l1(self, a: &[f32], b: &[f32]) -> f32 {
        self.sum(a.len(), |s, i| s + (a[i] - b[i]).abs())
    }

    /// The Euclidean norm, summed in f64.
    pub(super) fn norm(self, a: &[f32]) -> f64 {
        let sq = |x: f32| f64::from(x) * f64::from(x);
        // a halfvec's elements are widened one at a time, so its loop runs
        // in order; a vector's runs two f64 lanes, each taking a pair of
        // elements four apart
        let Self::Vector = self else {
            return libm::sqrt(a.iter().map(|x| sq(*x)).fold(0.0, |s, x| s + x));
        };
        let main = a.len() / 4 * 4;
        let mut acc = [0f64; 2];
        for k in (0..main).step_by(4) {
            for (j, lane) in acc.iter_mut().enumerate() {
                *lane += sq(a[k + j]) + sq(a[k + 2 + j]);
            }
        }
        let sum = a[main..].iter().fold(acc[0] + acc[1], |s, x| s + sq(*x));
        libm::sqrt(sum)
    }

    /// The distance named `how` between `a` and `b`.
    pub(super) fn measure(self, how: &str, a: &[f32], b: &[f32]) -> f64 {
        match how {
            "l2_distance" => libm::sqrt(f64::from(self.l2_squared(a, b))),
            "l2_squared_distance" => f64::from(self.l2_squared(a, b)),
            "inner_product" => f64::from(self.dot(a, b)),
            "negative_inner_product" => -f64::from(self.dot(a, b)),
            "cosine_distance" => self.cosine(a, b),
            "l1_distance" => f64::from(self.l1(a, b)),
            _ => libm::acos(f64::from(self.dot(a, b)).clamp(-1.0, 1.0)) / core::f64::consts::PI,
        }
    }
}
