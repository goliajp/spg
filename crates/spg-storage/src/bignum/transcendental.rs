//! Logarithms, exponentials and integer powers of a `BigNumeric`, each to
//! the number of fractional digits the caller asks for. The work runs a few
//! guard digits past that scale and rounds half away from zero once, at the
//! end; picking the scale (PostgreSQL's significant-digit rules) is the
//! caller's.

use core::cmp::Ordering;

use super::{BASE_DIGITS, BigNumeric};

/// Digits carried past the requested scale.
const GUARD: u16 = 10;

/// Fractional digits of the stored constants; a wider scale sums a series.
const CONST_DIGITS: u16 = 1100;

/// ln 2 to `CONST_DIGITS` fractional digits.
const LN2: &str = concat!(
    "0.",
    "693147180559945309417232121458176568075500134360255254120680009493393621969694715605863326",
    "996418687542001481020570685733685520235758130557032670751635075961930727570828371435190307",
    "038623891673471123350115364497955239120475172681574932065155524734139525882950453007095326",
    "366642654104239157814952043740430385500801944170641671518644712839968171784546957026271631",
    "064546150257207402481637773389638550695260668341137273873722928956493547025762652098859693",
    "201965058554764703306793654432547632744951250406069438147104689946506220167720424524529612",
    "687946546193165174681392672504103802546259656869144192871608293803172714367782654877566485",
    "085674077648451464439940461422603193096735402574446070308096085047486638523138181676751438",
    "667476647890881437141985494231519973548803751658612753529166100071053558249879414729509293",
    "113897155998205654392871700072180857610252368892132449713893203784393530887748259701715591",
    "070882368362758984258918535302436342143670611892367891923723146723217205340164925687274778",
    "234453534764811494186423867767744060695626573796008670762571991847340226514628379048830620",
    "33061144630073719489",
);

/// ln 10 to `CONST_DIGITS` fractional digits.
const LN10: &str = concat!(
    "2.",
    "302585092994045684017991454684364207601101488628772976033327900967572609677352480235997205",
    "089598298341967784042286248633409525465082806756666287369098781689482907208325554680843799",
    "894826233198528393505308965377732628846163366222287698219886746543667474404243274365155048",
    "934314939391479619404400222105101714174800368808401264708068556774321622835522011480466371",
    "565912137345074785694768346361679210180644507064800027750268491674655058685693567342067058",
    "113642922455440575892572420824131469568901675894025677631135691929203337658714166023010570",
    "308963457207544037084746994016826928280848118428931484852494864487192780967627127577539702",
    "766860595249671667418348570442250719796500471495105049221477656763693866297697952211071826",
    "454973477266242570942932258279850258550978526538320760672631716430950599508780752371033310",
    "119785754733154142180842754386359177811705430982748238504564801909561029929182431823752535",
    "770975053956518769751037497088869218020518933950723853920514463419726528728696511086257149",
    "219884997874887377134568620916705849807828059751193854445009978131146915934666241071846692",
    "31010759843831919129",
);

fn int(v: i128) -> BigNumeric {
    BigNumeric::from_i128(v, 0)
}

fn isqrt(n: u32) -> u32 {
    let mut r = 0;
    while (r + 1) * (r + 1) <= n {
        r += 1;
    }
    r
}

fn digit_count(n: i128) -> u16 {
    let mut m = n.unsigned_abs();
    let mut d = 1;
    while m >= 10 {
        m /= 10;
        d += 1;
    }
    d
}

impl BigNumeric {
    /// `floor(log10 |self|)`, the position of the leading digit; `None` for zero.
    #[must_use]
    pub fn decimal_weight(&self) -> Option<i64> {
        let top = *self.limbs.last()?;
        let top_digits = i64::from(digit_count(i128::from(top)));
        let below = (self.limbs.len() as i64 - 1) * BASE_DIGITS as i64;
        Some(below + top_digits - 1 - i64::from(self.scale))
    }

    /// `self · 10^k`, exact.
    #[must_use]
    pub fn shift10(&self, k: i64) -> Self {
        let scale = i64::from(self.scale) - k;
        if scale >= 0 {
            return BigNumeric {
                neg: self.neg,
                limbs: self.limbs.clone(),
                mysql_avg_scale: None,
                scale: scale as u16,
            };
        }
        let mut out = BigNumeric {
            neg: self.neg,
            limbs: Self::mul_pow10(&self.limbs, (-scale) as u32),
            mysql_avg_scale: None,
            scale: 0,
        };
        out.normalize();
        out
    }

    /// Rounded to `sig` significant digits; an integer keeps all of its own.
    fn round_sig(&self, sig: i64) -> Self {
        match self.decimal_weight() {
            Some(w) if sig - 1 - w >= 0 && sig - 1 - w < i64::from(self.scale) => {
                self.round_to((sig - 1 - w) as u16)
            }
            _ => self.clone(),
        }
    }

    fn quo(&self, divisor: &Self, scale: u16) -> Self {
        self.div(divisor, scale).expect("nonzero divisor")
    }

    /// `self / d` at this value's own scale, rounded half away from zero;
    /// one pass over the limbs.
    fn div_small(&self, d: u32) -> Self {
        let d = u64::from(d);
        let mut rem = 0;
        let mut limbs = self.limbs.clone();
        for limb in limbs.iter_mut().rev() {
            let cur = rem * super::BASE + u64::from(*limb);
            *limb = (cur / d) as u32;
            rem = cur % d;
        }
        if 2 * rem >= d {
            limbs = Self::add_mag(&limbs, &[1]);
        }
        let mut out = BigNumeric {
            neg: self.neg,
            limbs,
            mysql_avg_scale: None,
            scale: self.scale,
        };
        out.normalize();
        out
    }

    /// A stored constant cut to `scale`, or the series past its digits.
    fn constant(digits: &str, series: fn(u16) -> Self, scale: u16) -> Self {
        if scale >= CONST_DIGITS {
            return series(scale);
        }
        let point = digits.find('.').expect("a decimal constant");
        let cut = &digits[..point + 2 + usize::from(scale)];
        Self::from_decimal_str(cut)
            .expect("a decimal constant")
            .round_to(scale)
    }

    /// `atanh(1/n) = Σ 1 / ((2j+1) · n^(2j+1))`.
    fn atanh_inv(n: u32, scale: u16) -> Self {
        let mut power = int(1).round_to(scale).div_small(n);
        let mut sum = power.clone();
        let mut j = 3;
        loop {
            power = power.div_small(n * n);
            let term = power.div_small(j);
            if term.is_zero() {
                return sum;
            }
            sum = sum.add(&term);
            j += 2;
        }
    }

    fn ln2(scale: u16) -> Self {
        Self::constant(LN2, Self::ln2_series, scale)
    }

    fn ln10(scale: u16) -> Self {
        Self::constant(LN10, Self::ln10_series, scale)
    }

    /// ln 2 = 18·atanh(1/26) − 2·atanh(1/4801) + 8·atanh(1/8749).
    fn ln2_series(scale: u16) -> Self {
        let s = scale + 3;
        let a = Self::atanh_inv(26, s).mul(&int(18));
        let b = Self::atanh_inv(4801, s).mul(&int(2));
        let c = Self::atanh_inv(8749, s).mul(&int(8));
        a.sub(&b).add(&c).round_to(scale)
    }

    /// ln 10 = 3·ln 2 + ln 1.25, and ln 1.25 = 2·atanh(1/9).
    fn ln10_series(scale: u16) -> Self {
        let s = scale + 2;
        let l2 = Self::ln2_series(s).mul(&int(3));
        l2.add(&Self::atanh_inv(9, s).mul(&int(2))).round_to(scale)
    }

    /// `ln(self)` to `scale` fractional digits; `None` unless positive.
    #[must_use]
    pub fn ln_at(&self, scale: u16) -> Option<Self> {
        if self.neg || self.is_zero() {
            return None;
        }
        // self = m · 10^k, with m kept whole near 1 so its digits stay exact
        let near_one = self.cmp(&Self::from_i128(5, 1)) != Ordering::Less
            && self.cmp(&int(2)) != Ordering::Greater;
        let k = if near_one { 0 } else { self.decimal_weight()? };
        let ws = scale + GUARD;
        let mut m = self.shift10(-k).round_to(ws);
        // then m = m' · 2^e with m' in [2/3, 4/3)
        let two = int(2);
        let mut e = 0i128;
        while m.mul(&int(3)).cmp(&int(4)) != Ordering::Less {
            m = m.quo(&two, ws);
            e += 1;
        }
        while m.mul(&int(3)).cmp(&two) == Ordering::Less {
            m = m.mul(&two);
            e -= 1;
        }
        // ln m' = 2^(s+1) · atanh(t), t = (r − 1) / (r + 1) for r the
        // 2^s-th root of m': each root halves t and so shortens the series,
        // and doubles the error the extra digits absorb
        let roots = isqrt(u32::from(ws)) / 6;
        let wide = ws + (roots as u16 * 3) / 10 + 2;
        let mut r = m.round_to(wide);
        for _ in 0..roots {
            r = r.sqrt(wide).expect("a positive value");
        }
        let one = int(1);
        let t = r.sub(&one).quo(&r.add(&one), wide);
        let t2 = t.mul(&t).round_to(wide);
        let mut sum = t.clone();
        let mut power = t;
        let mut j = 3;
        loop {
            power = power.mul(&t2).round_to(wide);
            let term = power.div_small(j);
            if term.is_zero() {
                break;
            }
            sum = sum.add(&term);
            j += 2;
        }
        let mut out = sum.mul(&int(1 << (roots + 1)));
        if e != 0 {
            out = out.add(&Self::ln2(ws).mul(&int(e)));
        }
        if k != 0 {
            let k = i128::from(k);
            out = out.add(&Self::ln10(ws + digit_count(k)).mul(&int(k)));
        }
        Some(out.round_to(scale))
    }

    /// `e^self` to `scale` fractional digits. The caller bounds `|self|`
    /// (PostgreSQL stops at 6000).
    #[must_use]
    pub fn exp_at(&self, scale: u16) -> Self {
        // e^x = 10^k · e^r, r = x − k·ln 10 within ±1.2
        let k = self
            .quo(&Self::ln10(20), 0)
            .to_i128()
            .expect("exponent bounded by the caller");
        let wanted = (i64::from(scale) + k as i64).max(0) as u16 + GUARD;
        let ws = wanted + GUARD;
        let r = self
            .sub(&Self::ln10(ws + digit_count(k)).mul(&int(k)))
            .round_to(ws);
        let v = if r.neg {
            int(1).quo(&r.neg().exp_small(ws), ws)
        } else {
            r.exp_small(ws)
        };
        v.shift10(k as i64).round_to(scale)
    }

    /// e^t for a small non-negative t, as (e^(t / 2^h))^(2^h): a deeper cut
    /// shortens the series, and each squaring doubles the error the extra
    /// digits absorb.
    fn exp_small(&self, ws: u16) -> Self {
        let h = isqrt(u32::from(ws)).clamp(2, 29);
        let wide = ws + (h as u16 * 3) / 10 + 2;
        let t = self.round_to(wide).div_small(1 << h);
        let mut sum = int(1);
        let mut term = int(1).round_to(wide);
        let mut j = 1;
        loop {
            term = term.mul(&t).round_to(wide).div_small(j);
            if term.is_zero() {
                break;
            }
            sum = sum.add(&term);
            j += 1;
        }
        for _ in 0..h {
            sum = sum.mul(&sum).round_to(wide);
        }
        sum
    }

    /// `self^n` to `scale` fractional digits, `weight` estimating the
    /// result's decimal weight; `None` for zero to a negative power.
    #[must_use]
    pub fn pow_int_at(&self, n: i64, scale: u16, weight: i64) -> Option<Self> {
        if n == 0 {
            return Some(int(1).round_to(scale));
        }
        if self.is_zero() {
            return (n > 0).then(|| Self::from_i128(0, scale));
        }
        // each product rounds to `sig` digits; the error grows with the
        // number of products, which the extra digits absorb
        let sig = (i64::from(scale) + weight + 1).max(1) + i64::from(GUARD) + 20;
        let mut acc: Option<Self> = None;
        let mut square = self.clone();
        let mut m = n.unsigned_abs();
        loop {
            if m & 1 == 1 {
                acc = Some(match acc {
                    Some(a) => a.mul(&square).round_sig(sig),
                    None => square.clone(),
                });
            }
            m >>= 1;
            if m == 0 {
                break;
            }
            square = square.mul(&square).round_sig(sig);
        }
        let v = acc.expect("n is nonzero");
        Some(if n > 0 {
            v.round_to(scale)
        } else {
            int(1).quo(&v, scale + GUARD).round_to(scale)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dec(s: &str) -> BigNumeric {
        BigNumeric::from_decimal_str(s).unwrap()
    }

    #[test]
    fn the_series_agree_with_the_stored_constants() {
        for scale in [1, 16, 99, 1000, 1099] {
            assert_eq!(
                BigNumeric::ln2_series(scale),
                BigNumeric::ln2(scale),
                "{scale}"
            );
            assert_eq!(
                BigNumeric::ln10_series(scale),
                BigNumeric::ln10(scale),
                "{scale}"
            );
        }
        // past the stored digits the series answer
        let wide = BigNumeric::ln2(1200).to_decimal_str();
        assert!(wide.starts_with(LN2), "{wide}");
    }

    #[test]
    fn rounding_drops_digits_across_limbs() {
        for (v, scale, want) in [
            ("1.5", 0, "2"),
            ("-1.5", 0, "-2"),
            ("0.4999999999999999999", 0, "0"),
            ("0.999999999999999999995", 20, "1.00000000000000000000"),
            ("123456789.123456789123456789", 9, "123456789.123456789"),
            ("123456789.1234567895", 9, "123456789.123456790"),
            ("-0.0000000004", 9, "0.000000000"),
        ] {
            assert_eq!(dec(v).round_to(scale).to_decimal_str(), want, "{v}");
        }
    }

    #[test]
    fn logs_exps_and_powers_to_the_asked_scale() {
        assert_eq!(dec("1").decimal_weight(), Some(0));
        assert_eq!(dec("0.00012").decimal_weight(), Some(-4));
        assert_eq!(dec("123.5").shift10(-5).to_decimal_str(), "0.001235");
        assert_eq!(
            dec("0.0001").ln_at(20).unwrap().to_decimal_str(),
            "-9.21034037197618273607"
        );
        assert_eq!(
            dec("-2.5").exp_at(18).to_decimal_str(),
            "0.082084998623898795"
        );
        assert_eq!(
            dec("1.5").pow_int_at(-3, 16, 0).unwrap().to_decimal_str(),
            "0.2962962962962963"
        );
        assert_eq!(BigNumeric::from_i128(0, 0).pow_int_at(-1, 16, 0), None);
        assert_eq!(dec("-0.5").ln_at(16), None);
    }
}
