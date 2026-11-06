//! PostgreSQL's registered casts among the base types SPG has, and the
//! assignment rule built on them: which typed value a column of another
//! type takes when it is written.

use spg_storage::DataType;

use crate::describe::array_element_type;
use crate::system_catalog::pg_type_oid;

// v7.39 (round 635, F18) — the casts SPG performs, with PG's context
// and method for each.
// The table was not written from PG's source: it is PG's registered
// casts restricted to the 33 base types SPG has, and rounds 633 and 634
// then PROBED every one of them against the engine, closing the 23 it
// could not do. So each row here is a conversion the engine was
// measured to perform, which is why the catalog can be published at all
// — an earlier cut was held back rather than claim conversions the
// engine refuses.
// `castsource` / `casttarget` are PG's own type oids, which is what
// SPG's pg_type already reports, so a join against it resolves.
// `castfunc` is 0 throughout: PG names an implementation function per
// row and SPG has no pg_proc entry for one, and a client reads the
// context and the method rather than the function. Recorded as a
// divergence rather than invented.
pub(crate) const CASTS: &[(i64, i64, &str, &str)] = &[
    (16, 23, "e", "f"),     // bool -> int4
    (16, 25, "a", "f"),     // bool -> text
    (16, 1042, "a", "f"),   // bool -> bpchar
    (16, 1043, "a", "f"),   // bool -> varchar
    (17, 20, "e", "f"),     // bytea -> int8
    (17, 21, "e", "f"),     // bytea -> int2
    (17, 23, "e", "f"),     // bytea -> int4
    (18, 23, "e", "f"),     // char -> int4
    (18, 25, "i", "f"),     // char -> text
    (18, 1042, "a", "f"),   // char -> bpchar
    (18, 1043, "a", "f"),   // char -> varchar
    (19, 25, "i", "f"),     // name -> text
    (19, 1042, "a", "f"),   // name -> bpchar
    (19, 1043, "a", "f"),   // name -> varchar
    (20, 17, "e", "f"),     // int8 -> bytea
    (20, 21, "a", "f"),     // int8 -> int2
    (20, 23, "a", "f"),     // int8 -> int4
    (20, 24, "i", "f"),     // int8 -> regproc
    (20, 26, "i", "f"),     // int8 -> oid
    (20, 700, "i", "f"),    // int8 -> float4
    (20, 701, "i", "f"),    // int8 -> float8
    (20, 790, "a", "f"),    // int8 -> money
    (20, 1560, "e", "f"),   // int8 -> bit
    (20, 1700, "i", "f"),   // int8 -> numeric
    (21, 17, "e", "f"),     // int2 -> bytea
    (21, 20, "i", "f"),     // int2 -> int8
    (21, 23, "i", "f"),     // int2 -> int4
    (21, 24, "i", "f"),     // int2 -> regproc
    (21, 26, "i", "f"),     // int2 -> oid
    (21, 700, "i", "f"),    // int2 -> float4
    (21, 701, "i", "f"),    // int2 -> float8
    (21, 1700, "i", "f"),   // int2 -> numeric
    (23, 16, "e", "f"),     // int4 -> bool
    (23, 17, "e", "f"),     // int4 -> bytea
    (23, 18, "e", "f"),     // int4 -> char
    (23, 20, "i", "f"),     // int4 -> int8
    (23, 21, "a", "f"),     // int4 -> int2
    (23, 24, "i", "b"),     // int4 -> regproc
    (23, 26, "i", "b"),     // int4 -> oid
    (23, 700, "i", "f"),    // int4 -> float4
    (23, 701, "i", "f"),    // int4 -> float8
    (23, 790, "a", "f"),    // int4 -> money
    (23, 1560, "e", "f"),   // int4 -> bit
    (23, 1700, "i", "f"),   // int4 -> numeric
    (24, 20, "a", "f"),     // regproc -> int8
    (24, 23, "a", "b"),     // regproc -> int4
    (24, 26, "i", "b"),     // regproc -> oid
    (25, 18, "a", "f"),     // text -> char
    (25, 19, "i", "f"),     // text -> name
    (25, 142, "e", "f"),    // text -> xml
    (25, 1042, "i", "b"),   // text -> bpchar
    (25, 1043, "i", "b"),   // text -> varchar
    (26, 20, "a", "f"),     // oid -> int8
    (26, 23, "a", "b"),     // oid -> int4
    (26, 24, "i", "b"),     // oid -> regproc
    (114, 3802, "a", "i"),  // json -> jsonb
    (142, 25, "a", "b"),    // xml -> text
    (142, 1042, "a", "b"),  // xml -> bpchar
    (142, 1043, "a", "b"),  // xml -> varchar
    (650, 25, "a", "f"),    // cidr -> text
    (650, 869, "i", "b"),   // cidr -> inet
    (650, 1042, "a", "f"),  // cidr -> bpchar
    (650, 1043, "a", "f"),  // cidr -> varchar
    (700, 20, "a", "f"),    // float4 -> int8
    (700, 21, "a", "f"),    // float4 -> int2
    (700, 23, "a", "f"),    // float4 -> int4
    (700, 701, "i", "f"),   // float4 -> float8
    (700, 1700, "a", "f"),  // float4 -> numeric
    (701, 20, "a", "f"),    // float8 -> int8
    (701, 21, "a", "f"),    // float8 -> int2
    (701, 23, "a", "f"),    // float8 -> int4
    (701, 700, "a", "f"),   // float8 -> float4
    (701, 1700, "a", "f"),  // float8 -> numeric
    (790, 1700, "a", "f"),  // money -> numeric
    (869, 25, "a", "f"),    // inet -> text
    (869, 650, "a", "f"),   // inet -> cidr
    (869, 1042, "a", "f"),  // inet -> bpchar
    (869, 1043, "a", "f"),  // inet -> varchar
    (1042, 18, "a", "f"),   // bpchar -> char
    (1042, 19, "i", "f"),   // bpchar -> name
    (1042, 25, "i", "f"),   // bpchar -> text
    (1042, 142, "e", "f"),  // bpchar -> xml
    (1042, 1042, "i", "f"), // bpchar -> bpchar
    (1042, 1043, "i", "f"), // bpchar -> varchar
    (1043, 18, "a", "f"),   // varchar -> char
    (1043, 19, "i", "f"),   // varchar -> name
    (1043, 25, "i", "b"),   // varchar -> text
    (1043, 142, "e", "f"),  // varchar -> xml
    (1043, 1042, "i", "b"), // varchar -> bpchar
    (1043, 1043, "i", "f"), // varchar -> varchar
    (1082, 1114, "i", "f"), // date -> timestamp
    (1082, 1184, "i", "f"), // date -> timestamptz
    (1083, 1083, "i", "f"), // time -> time
    (1083, 1186, "i", "f"), // time -> interval
    (1083, 1266, "i", "f"), // time -> timetz
    (1114, 1082, "a", "f"), // timestamp -> date
    (1114, 1083, "a", "f"), // timestamp -> time
    (1114, 1114, "i", "f"), // timestamp -> timestamp
    (1114, 1184, "i", "f"), // timestamp -> timestamptz
    (1184, 1082, "a", "f"), // timestamptz -> date
    (1184, 1083, "a", "f"), // timestamptz -> time
    (1184, 1114, "a", "f"), // timestamptz -> timestamp
    (1184, 1184, "i", "f"), // timestamptz -> timestamptz
    (1184, 1266, "a", "f"), // timestamptz -> timetz
    (1186, 1083, "a", "f"), // interval -> time
    (1186, 1186, "i", "f"), // interval -> interval
    (1266, 1083, "a", "f"), // timetz -> time
    (1266, 1266, "i", "f"), // timetz -> timetz
    (1560, 20, "e", "f"),   // bit -> int8
    (1560, 23, "e", "f"),   // bit -> int4
    (1560, 1560, "i", "f"), // bit -> bit
    (1560, 1562, "i", "b"), // bit -> varbit
    (1562, 1560, "i", "b"), // varbit -> bit
    (1562, 1562, "i", "f"), // varbit -> varbit
    (1700, 20, "a", "f"),   // numeric -> int8
    (1700, 21, "a", "f"),   // numeric -> int2
    (1700, 23, "a", "f"),   // numeric -> int4
    (1700, 700, "i", "f"),  // numeric -> float4
    (1700, 701, "i", "f"),  // numeric -> float8
    (1700, 790, "a", "f"),  // numeric -> money
    (1700, 1700, "i", "f"), // numeric -> numeric
    (3802, 16, "e", "f"),   // jsonb -> bool
    (3802, 20, "e", "f"),   // jsonb -> int8
    (3802, 21, "e", "f"),   // jsonb -> int2
    (3802, 23, "e", "f"),   // jsonb -> int4
    (3802, 114, "a", "i"),  // jsonb -> json
    (3802, 700, "e", "f"),  // jsonb -> float4
    (3802, 701, "e", "f"),  // jsonb -> float8
    (3802, 1700, "e", "f"), // jsonb -> numeric
    (3904, 4451, "e", "f"), // int4range -> int4multirange
    (3906, 4532, "e", "f"), // numrange -> nummultirange
    (3908, 4533, "e", "f"), // tsrange -> tsmultirange
    (3910, 4534, "e", "f"), // tstzrange -> tstzmultirange
    (3912, 4535, "e", "f"), // daterange -> datemultirange
    (3926, 4536, "e", "f"), // int8range -> int8multirange
];

/// Whether a value of type `from` may be written to a column of type
/// `to`, as PostgreSQL decides it for INSERT, UPDATE and a column
/// default: the same type, a cast registered as implicit or assignment,
/// any type into a string type, or arrays whose elements qualify. A type
/// outside the table is not judged, so the answer there is yes.
pub(crate) fn assignable(from: DataType, to: DataType) -> bool {
    let (f, t) = (pg_type_oid(from), pg_type_oid(to));
    if f == t || matches!(t, 19 | 25 | 1042 | 1043) {
        return true;
    }
    match (array_element_type(from), array_element_type(to)) {
        (Some(a), Some(b)) => return assignable(a, b),
        (Some(a), None) => return !known(pg_type_oid(a)) || !known(t),
        (None, Some(b)) => return !known(f) || !known(pg_type_oid(b)),
        (None, None) => {}
    }
    if REG.contains(&f) || REG.contains(&t) {
        return reg_assignable(f, t);
    }
    if !known(f) || !known(t) {
        return true;
    }
    registered(f, t).is_some_and(|ctx| ctx != "e")
}

/// The context of the registered cast from `f` to `t`. The table is in
/// source, target order.
fn registered(f: i64, t: i64) -> Option<&'static str> {
    let i = CASTS
        .binary_search_by(|&(s, d, ..)| (s, d).cmp(&(f, t)))
        .ok()?;
    Some(CASTS[i].2)
}

/// The types the table holds every cast of, in order; uuid has none.
const KNOWN: [i64; 42] = [
    16, 17, 18, 19, 20, 21, 23, 24, 25, 26, 114, 142, 650, 700, 701, 790, 869, 1042, 1043, 1082,
    1083, 1114, 1184, 1186, 1266, 1560, 1562, 1700, 2950, 3802, 3904, 3906, 3908, 3910, 3912, 3926,
    4451, 4532, 4533, 4534, 4535, 4536,
];

fn known(oid: i64) -> bool {
    KNOWN.binary_search(&oid).is_ok()
}

/// The object-identifier types. Their casts follow one pattern on
/// PostgreSQL 18.6, so they are a rule rather than rows.
const REG: [i64; 11] = [
    24, 2202, 2203, 2204, 2205, 2206, 3734, 3769, 4089, 4096, 4191,
];

fn reg_assignable(f: i64, t: i64) -> bool {
    (matches!(f, 20 | 21 | 23 | 26) && REG.contains(&t))
        || (REG.contains(&f) && matches!(t, 20 | 23 | 26))
        || (matches!(f, 25 | 1043) && t == 2205)
        || matches!(
            (f, t),
            (24, 2202) | (2202, 24) | (2203, 2204) | (2204, 2203)
        )
}

/// The casts PostgreSQL registers among the geometric types and between
/// the two MAC address types, which the table above leaves out.
const OTHER_CASTS: &[(i64, i64)] = &[
    (600, 603),
    (601, 600),
    (602, 604),
    (603, 600),
    (603, 601),
    (603, 604),
    (603, 718),
    (604, 600),
    (604, 602),
    (604, 603),
    (604, 718),
    (718, 600),
    (718, 603),
    (718, 604),
    (774, 829),
    (829, 774),
];

fn known_explicitly(oid: i64) -> bool {
    known(oid) || OTHER_CASTS.iter().any(|&(s, d)| s == oid || d == oid)
}

/// Whether `from` converts to `to` by an explicit cast, as PostgreSQL
/// decides it: the same type, any registered cast, through the text form
/// of a string type in either direction, or arrays whose elements do. A
/// type outside the tables is not judged, so the answer there is yes.
pub(crate) fn castable(from: DataType, to: DataType) -> bool {
    let (f, t) = (pg_type_oid(from), pg_type_oid(to));
    let string = |o: i64| matches!(o, 19 | 25 | 1042 | 1043);
    if f == t || string(f) || string(t) {
        return true;
    }
    match (array_element_type(from), array_element_type(to)) {
        (Some(a), Some(b)) => return castable(a, b),
        (Some(_), None) => return !known_explicitly(t),
        (None, Some(_)) => return !known_explicitly(f),
        (None, None) => {}
    }
    if REG.contains(&f) || REG.contains(&t) {
        return reg_assignable(f, t) || !known_explicitly(f) || !known_explicitly(t);
    }
    if !known_explicitly(f) || !known_explicitly(t) {
        return true;
    }
    registered(f, t).is_some() || OTHER_CASTS.contains(&(f, t))
}

/// The types a value of type `t` may have been written as, where one
/// representation holds several: a value alone cannot tell them apart.
pub(crate) fn written_as(t: DataType) -> &'static [DataType] {
    match t {
        DataType::Timestamp | DataType::Timestamptz => {
            &[DataType::Timestamp, DataType::Timestamptz]
        }
        DataType::BigInt | DataType::Oid => &[DataType::BigInt, DataType::Oid],
        DataType::Json | DataType::Jsonb => &[DataType::Json, DataType::Jsonb],
        DataType::Bit(_) | DataType::BitVarying(_) => &[DataType::Bit(0), DataType::BitVarying(0)],
        _ => &[],
    }
}

#[cfg(test)]
mod tests {
    use super::{CASTS, KNOWN};

    #[test]
    fn the_tables_are_in_the_order_their_lookups_assume() {
        assert!(
            CASTS
                .windows(2)
                .all(|w| (w[0].0, w[0].1) < (w[1].0, w[1].1))
        );
        let mut types: alloc::vec::Vec<i64> = CASTS.iter().flat_map(|&(s, d, ..)| [s, d]).collect();
        types.push(2950);
        types.sort_unstable();
        types.dedup();
        assert_eq!(types, KNOWN);
    }
}
