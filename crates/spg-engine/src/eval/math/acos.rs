//! `acos` and `asin` rounded to the nearest double, as glibc's are on the inputs
//! PostgreSQL 18.6 was measured with; the `libm` crate's is off by one unit
//! in the last place now and then. Its answer and the doubles either side
//! of it are tried, and the one whose cosine, worked out to about twice a
//! double's precision, lies nearest the input wins.

/// A value held as the unevaluated sum of two doubles.
#[derive(Clone, Copy)]
struct Dd(f64, f64);

fn two_sum(a: f64, b: f64) -> Dd {
    let s = a + b;
    let bb = s - a;
    Dd(s, (a - (s - bb)) + (b - bb))
}

fn quick_sum(a: f64, b: f64) -> Dd {
    let s = a + b;
    Dd(s, b - (s - a))
}

fn two_prod(a: f64, b: f64) -> Dd {
    let p = a * b;
    Dd(p, libm::fma(a, b, -p))
}

impl Dd {
    fn add(self, o: Self) -> Self {
        let s = two_sum(self.0, o.0);
        let t = two_sum(self.1, o.1);
        let n = quick_sum(s.0, s.1 + t.0);
        quick_sum(n.0, n.1 + t.1)
    }

    fn mul(self, o: Self) -> Self {
        let p = two_prod(self.0, o.0);
        quick_sum(p.0, p.1 + (self.0 * o.1 + self.1 * o.0))
    }

    fn div(self, d: f64) -> Self {
        let q = self.0 / d;
        let p = two_prod(q, d);
        let s = two_sum(self.0, -p.0);
        quick_sum(q, (s.0 + (s.1 - p.1 + self.1)) / d)
    }

    fn neg(self) -> Self {
        Self(-self.0, -self.1)
    }
}

/// π/2 to about 107 bits.
const HALF_PI: Dd = Dd(1.570_796_326_794_896_6, 6.123_233_995_736_766e-17);

/// `sin(r)` for `|r|` up to about π/2, by its series.
fn sin(r: Dd) -> Dd {
    let r2 = r.mul(r);
    let (mut term, mut sum, mut k) = (r, r, 1.0);
    // the 37th power over its factorial is below 1e-36 for |r| <= π/2
    for _ in 0..18 {
        term = term.mul(r2).div((k + 1.0) * (k + 2.0)).neg();
        sum = sum.add(term);
        k += 2.0;
    }
    sum
}

/// The double next to `y` toward `up` or away.
fn next(y: f64, up: bool) -> f64 {
    if y == 0.0 {
        return if up {
            f64::from_bits(1)
        } else {
            -f64::from_bits(1)
        };
    }
    let away = (y > 0.0) == up;
    f64::from_bits(if away {
        y.to_bits() + 1
    } else {
        y.to_bits() - 1
    })
}

/// Of `y` and the doubles either side of it, the one `f` puts nearest `x`.
fn nearest(x: f64, y: f64, f: fn(f64) -> Dd) -> f64 {
    let off = |c: f64| {
        let d = f(c).add(Dd(-x, 0.0));
        (d.0 + d.1).abs()
    };
    let mut best = (y, off(y));
    for c in [next(y, false), next(y, true)] {
        let o = off(c);
        if o < best.1 {
            best = (c, o);
        }
    }
    best.0
}

pub(crate) fn acos(x: f64) -> f64 {
    let y = libm::acos(x);
    if !(-1.0..=1.0).contains(&x) || y.is_nan() {
        return y;
    }
    // cos(c) is -sin(c - π/2)
    nearest(x, y, |c| sin(Dd(c, 0.0).add(HALF_PI.neg())).neg())
}

pub(crate) fn asin(x: f64) -> f64 {
    let y = libm::asin(x);
    if !(-1.0..=1.0).contains(&x) || y.is_nan() {
        return y;
    }
    nearest(x, y, |c| sin(Dd(c, 0.0)))
}
