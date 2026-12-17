//! The hash a row of a HASH-partitioned table is placed by, as PostgreSQL
//! 18.6 computes it: each non-NULL key column's extended hash under the
//! partition seed, combined in order; the row belongs to the partition
//! whose remainder is that hash modulo the modulus. The 32-bit and byte
//! hashes are Bob Jenkins' lookup3, which PostgreSQL's hash functions use.

use alloc::format;
use alloc::vec::Vec;

use spg_storage::bignum::BigNumeric;
use spg_storage::{NumericKind, Value};

const PARTITION_SEED: u64 = 0x7A5B_2236_7996_DCFD;
/// 2000-01-01, PostgreSQL's epoch, in SPG's days and microseconds since 1970.
const EPOCH_DAYS: i32 = 10_957;
const EPOCH_MICROS: i64 = 946_684_800_000_000;

fn mix(a: &mut u32, b: &mut u32, c: &mut u32) {
    *a = a.wrapping_sub(*c);
    *a ^= c.rotate_left(4);
    *c = c.wrapping_add(*b);
    *b = b.wrapping_sub(*a);
    *b ^= a.rotate_left(6);
    *a = a.wrapping_add(*c);
    *c = c.wrapping_sub(*b);
    *c ^= b.rotate_left(8);
    *b = b.wrapping_add(*a);
    *a = a.wrapping_sub(*c);
    *a ^= c.rotate_left(16);
    *c = c.wrapping_add(*b);
    *b = b.wrapping_sub(*a);
    *b ^= a.rotate_left(19);
    *a = a.wrapping_add(*c);
    *c = c.wrapping_sub(*b);
    *c ^= b.rotate_left(4);
    *b = b.wrapping_add(*a);
}

fn finish(a: &mut u32, b: &mut u32, c: &mut u32) {
    *c ^= *b;
    *c = c.wrapping_sub(b.rotate_left(14));
    *a ^= *c;
    *a = a.wrapping_sub(c.rotate_left(11));
    *b ^= *a;
    *b = b.wrapping_sub(a.rotate_left(25));
    *c ^= *b;
    *c = c.wrapping_sub(b.rotate_left(16));
    *a ^= *c;
    *a = a.wrapping_sub(c.rotate_left(4));
    *b ^= *a;
    *b = b.wrapping_sub(a.rotate_left(14));
    *c ^= *b;
    *c = c.wrapping_sub(b.rotate_left(24));
}

/// The state both hashes start from: the length folded in, then the seed.
fn start(len: u32, seed: u64) -> (u32, u32, u32) {
    let init = 0x9e37_79b9_u32.wrapping_add(len).wrapping_add(3_923_095);
    let (mut a, mut b, mut c) = (init, init, init);
    if seed != 0 {
        a = a.wrapping_add((seed >> 32) as u32);
        b = b.wrapping_add(seed as u32);
        mix(&mut a, &mut b, &mut c);
    }
    (a, b, c)
}

fn hash_u32(k: u32, seed: u64) -> u64 {
    let (mut a, mut b, mut c) = start(4, seed);
    a = a.wrapping_add(k);
    finish(&mut a, &mut b, &mut c);
    (u64::from(b) << 32) | u64::from(c)
}

fn hash_bytes(k: &[u8], seed: u64) -> u64 {
    let (mut a, mut b, mut c) = start(k.len() as u32, seed);
    let word = |w: &[u8]| {
        w.iter()
            .enumerate()
            .fold(0u32, |acc, (i, byte)| acc | (u32::from(*byte) << (8 * i)))
    };
    let mut rest = k;
    while rest.len() >= 12 {
        a = a.wrapping_add(word(&rest[0..4]));
        b = b.wrapping_add(word(&rest[4..8]));
        c = c.wrapping_add(word(&rest[8..12]));
        mix(&mut a, &mut b, &mut c);
        rest = &rest[12..];
    }
    // the tail; the lowest byte of `c` is left to the length
    let n = rest.len();
    a = a.wrapping_add(word(&rest[..n.min(4)]));
    if n > 4 {
        b = b.wrapping_add(word(&rest[4..n.min(8)]));
    }
    if n > 8 {
        c = c.wrapping_add(word(&rest[8..n]) << 8);
    }
    finish(&mut a, &mut b, &mut c);
    (u64::from(b) << 32) | u64::from(c)
}

/// An int8's hash: its high half folded into its low one, as a 32-bit hash.
fn hash_i64(v: i64, seed: u64) -> u64 {
    let (lo, hi) = (v as u32, (v >> 32) as u32);
    hash_u32(if v >= 0 { lo ^ hi } else { lo ^ !hi }, seed)
}

/// A float8's hash, a float4 widened to it; both zeros, and every NaN, alike.
fn hash_f64(v: f64) -> u64 {
    if v == 0.0 {
        return PARTITION_SEED;
    }
    let v = if v.is_nan() { f64::NAN } else { v };
    hash_bytes(&v.to_bits().to_le_bytes(), PARTITION_SEED)
}

/// A numeric's hash: its base-10000 digits between the outermost ones that
/// are not zero, and the power of the first.
fn hash_numeric(text: &str) -> u64 {
    let text = text.trim_start_matches('-');
    let (whole, part) = text.split_once('.').unwrap_or((text, ""));
    let mut digits: Vec<u8> = alloc::vec![b'0'; (4 - whole.len() % 4) % 4];
    digits.extend(whole.bytes());
    let mut weight = (digits.len() / 4) as i64 - 1;
    digits.extend(part.bytes());
    digits.resize(digits.len().next_multiple_of(4), b'0');
    let groups: Vec<u16> = (digits.chunks(4))
        .map(|g| g.iter().fold(0, |n, d| n * 10 + u16::from(d - b'0')))
        .collect();
    let Some(first) = groups.iter().position(|g| *g != 0) else {
        return PARTITION_SEED.wrapping_sub(1);
    };
    weight -= first as i64;
    let last = groups.iter().rposition(|g| *g != 0).unwrap_or(first);
    let bytes: Vec<u8> = (groups[first..=last].iter())
        .flat_map(|g| g.to_le_bytes())
        .collect();
    hash_bytes(&bytes, PARTITION_SEED) ^ weight as u64
}

/// A key column's extended hash under the partition seed; `None` for NULL,
/// which the row's hash leaves out.
fn column_hash(v: &Value<'_>) -> Option<u64> {
    Some(match v {
        Value::Null => return None,
        Value::Bool(b) => hash_u32(u32::from(*b), PARTITION_SEED),
        Value::Float(f) => hash_f64(*f),
        Value::Real(f) => hash_f64(f64::from(*f)),
        Value::Uuid(u) => hash_bytes(&u[..], PARTITION_SEED),
        Value::Numeric { kind, .. } if *kind != NumericKind::Finite => PARTITION_SEED,
        Value::Numeric { scaled, scale, .. } => {
            hash_numeric(&BigNumeric::from_i128(*scaled, *scale).to_decimal_str())
        }
        Value::NumericBig(n) => hash_numeric(&n.to_decimal_str()),
        Value::SmallInt(n) => hash_u32(i32::from(*n) as u32, PARTITION_SEED),
        Value::Int(n) => hash_u32(*n as u32, PARTITION_SEED),
        Value::BigInt(n) => hash_i64(*n, PARTITION_SEED),
        Value::Date(d) => hash_u32(d.wrapping_sub(EPOCH_DAYS) as u32, PARTITION_SEED),
        Value::Timestamp(m) => hash_i64(m.wrapping_sub(EPOCH_MICROS), PARTITION_SEED),
        Value::Text(s) => hash_bytes(s.as_bytes(), PARTITION_SEED),
        // trailing blanks do not count
        Value::BpChar(s) => hash_bytes(s.trim_end_matches(' ').as_bytes(), PARTITION_SEED),
        Value::ZeroDate | Value::ZeroTimestamp => {
            hash_i64(crate::zero_dates::place(v)?, PARTITION_SEED)
        }
        other => unreachable!("a HASH partition key of a type the DDL refuses: {other:?}"),
    })
}

/// The row's partition hash over its key columns, in key order.
pub(crate) fn row_hash(key: &[Value<'_>]) -> u64 {
    key.iter().filter_map(column_hash).fold(0u64, |h, col| {
        h ^ col
            .wrapping_add(0x49a0_f4dd_15e5_a8e3)
            .wrapping_add(h << 54)
            .wrapping_add(h >> 7)
    })
}

/// The hash a HASH child made before 9.2 was placed by: FNV-1a 64 over a
/// type-tagged encoding of the first key column. Not PostgreSQL's.
pub(crate) fn pg_compatible_hash(value: &Value<'_>) -> u64 {
    // FNV-1a 64-bit (RFC reference constants — deterministic
    // across hosts + endianness).
    const FNV_OFFSET: u64 = 0xcbf29ce484222325;
    const FNV_PRIME: u64 = 0x100000001b3;
    let mut h: u64 = FNV_OFFSET;
    let mut feed = |bytes: &[u8]| {
        for &b in bytes {
            h ^= u64::from(b);
            h = h.wrapping_mul(FNV_PRIME);
        }
    };
    // Type-tag first so two values of different types never alias
    // even when their byte layout happens to coincide.
    match value {
        Value::Null => feed(&[0u8]),
        Value::Bool(b) => {
            feed(&[1u8]);
            feed(&[u8::from(*b)]);
        }
        Value::SmallInt(n) => {
            feed(&[2u8]);
            feed(&n.to_le_bytes());
        }
        Value::Int(n) => {
            feed(&[3u8]);
            feed(&n.to_le_bytes());
        }
        Value::BigInt(n) => {
            feed(&[4u8]);
            feed(&n.to_le_bytes());
        }
        Value::Float(f) => {
            feed(&[6u8]);
            feed(&f.to_bits().to_le_bytes());
        }
        Value::Text(s) => {
            feed(&[7u8]);
            feed(s.as_bytes());
        }
        Value::Date(d) => {
            feed(&[8u8]);
            feed(&d.to_le_bytes());
        }
        Value::Timestamp(m) => {
            feed(&[9u8]);
            feed(&m.to_le_bytes());
        }
        // Anything else (Bytea, Numeric, UUID, JSON, Vector,
        // Interval, Time, Array, …) folds through its Debug form
        // for now — same determinism guarantee, lower binary
        // compatibility with PG. v7.37.16.13 will replace per
        // type.
        other => {
            feed(&[255u8]);
            feed(format!("{other:?}").as_bytes());
        }
    }
    h
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec::Vec;

    // every expected value is PostgreSQL 18.6's, under the partition seed
    #[test]
    fn the_column_hashes_are_postgresqls() {
        let pg = |v: i64| v as u64;
        for (v, want) in [
            (0, -4403592609991167795),
            (1, 5968994663651403477),
            (-1, -5017072347659237694),
            (5, -2840406021921404358),
            (i32::MAX, -6050265599104649060),
            (i32::MIN, 4938542303000433043),
            (123456, 7518462043501142587),
        ] {
            assert_eq!(column_hash(&Value::Int(v)), Some(pg(want)), "int4 {v}");
        }
        for (v, want) in [(32767, -6436696229286267413), (-32768, 5885242512097991578)] {
            assert_eq!(column_hash(&Value::SmallInt(v)), Some(pg(want)), "int2 {v}");
        }
        for (v, want) in [
            (4294967296, 5968994663651403477),
            (-4294967297, 2147707635919668551),
            (i64::MAX, 4938542303000433043),
            (i64::MIN, -6050265599104649060),
            (1234567890123, 4234184308168508908),
        ] {
            assert_eq!(column_hash(&Value::BigInt(v)), Some(pg(want)), "int8 {v}");
        }
        assert_eq!(hash_u32(5, 0), pg(-9138765687874534020));
    }

    #[test]
    fn the_text_hash_is_postgresqls_for_every_tail_length() {
        let src = "abcdefghijklmnopqrstuvwxyz0123456789";
        let want: [i64; 31] = [
            -5700645584453517373,
            -6705225459120232837,
            596009030900183869,
            3628778498291917250,
            4029384952263848046,
            4809259092934399961,
            -658605897836517514,
            -1516236981150442578,
            -7754745184861941070,
            -7860738947571725408,
            -8306284229451770207,
            -2046435308545367432,
            -7876791541613377658,
            -6785754114725280077,
            -5209977316171801933,
            3744103518171237272,
            -2963246452690924729,
            -4290088002765369671,
            -3976194482402635722,
            6411573653485454739,
            -3730286019426601237,
            -9009476528635760866,
            1804191968730614896,
            -7324642668702903167,
            -10959101940276370,
            1383018584709609407,
            -7171292135076916904,
            -3591893460407905134,
            -5796803543855781931,
            -6585685641171239353,
            6288301289192221736,
        ];
        for (n, want) in want.iter().enumerate() {
            let v = Value::text(&src[..n]);
            assert_eq!(column_hash(&v), Some(*want as u64), "length {n}");
        }
        let v = Value::text("héllo wörld 日本語");
        assert_eq!(column_hash(&v), Some(2366358897118118539_i64 as u64));
    }

    #[test]
    fn dates_and_timestamps_hash_from_postgresqls_epoch() {
        // 2024-02-29 is day 8825 of PostgreSQL's epoch; the instant is
        // 2024-01-02 03:04:05.678901
        let day = 8825 + EPOCH_DAYS;
        assert_eq!(
            column_hash(&Value::Date(day)),
            Some(-7425094147693931516_i64 as u64)
        );
        let micros = 1_704_164_645_678_901;
        assert_eq!(
            column_hash(&Value::Timestamp(micros)),
            Some(5138904531767681678_i64 as u64)
        );
    }

    #[test]
    fn numbers_booleans_and_uuids_hash_as_on_postgresql() {
        let pg = |v: i64| Some(v as u64);
        for (v, want) in [
            ("0", 8816678312871386364),
            ("0.00", 8816678312871386364),
            ("1", -3231555093127941538),
            ("1.0", -3231555093127941538),
            ("-1", -3231555093127941538),
            ("10000", -3231555093127941537),
            ("99990000", -992710135904545881),
            ("123.456", 1933991515628376342),
            ("0.00001", -7869483101049934923),
            ("-0.5", 1392207227984804232),
            (
                "10000000000000000000000000000000000000000",
                -3231555093127941548,
            ),
            ("123456789012345678901234567890.12345", -8357065411097870096),
        ] {
            let n = BigNumeric::from_decimal_str(v).unwrap();
            let got = match n.to_i128() {
                Some(scaled) => column_hash(&Value::Numeric {
                    scaled,
                    scale: n.scale(),
                    kind: NumericKind::Finite,
                }),
                None => column_hash(&Value::NumericBig(n.into())),
            };
            assert_eq!(got, pg(want), "numeric {v}");
        }
        for (v, want) in [
            (0.0, 8816678312871386365),
            (-0.0, 8816678312871386365),
            (1.5, -2826383321045882978),
            (1.1, 6907652495142231719),
            (-f64::NAN, -6475869854796787835),
            (f64::INFINITY, -4970436883654098436),
        ] {
            assert_eq!(column_hash(&Value::Float(v)), pg(want), "float8 {v}");
        }
        assert_eq!(column_hash(&Value::Real(1.1)), pg(5226288866980618871));
        assert_eq!(column_hash(&Value::Bool(true)), pg(5968994663651403477));
        assert_eq!(column_hash(&Value::Bool(false)), pg(-4403592609991167795));
        let uuid = 0xa0ee_bc99_9c0b_4ef8_bb6d_6bb9_bd38_0a11_u128.to_be_bytes();
        assert_eq!(column_hash(&Value::Uuid(uuid)), pg(424513190990560493));
    }

    #[test]
    fn rows_land_where_postgresql_puts_them() {
        // modulus 3: PostgreSQL places 2,4,6,8 at 0, 3,7 at 1, 1,5,9 at 2
        let place: Vec<u64> = (1..=9).map(|v| row_hash(&[Value::Int(v)]) % 3).collect();
        assert_eq!(place, [2, 0, 1, 0, 2, 0, 1, 0, 2]);
    }
}
