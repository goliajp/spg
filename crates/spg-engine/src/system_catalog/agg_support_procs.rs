// CODEGEN: PostgreSQL 18.6's pg_proc rows for its aggregate support functions
//! The functions PostgreSQL 18.6's own aggregates are built of, which a
//! `CREATE AGGREGATE` may name and a query may call: transition, final and
//! combine functions, and the larger / smaller pairs.

/// `(oid, proname, prokind, pronargs, prorettype)`.
pub(crate) const FUNCS: &[(i64, &str, &str, i32, i64)] = &[
    (208, "float4_accum", "f", 2, 1022),
    (209, "float4larger", "f", 2, 700),
    (211, "float4smaller", "f", 2, 700),
    (222, "float8_accum", "f", 2, 1022),
    (223, "float8larger", "f", 2, 701),
    (224, "float8smaller", "f", 2, 701),
    (276, "float8_combine", "f", 2, 1022),
    (458, "text_larger", "f", 2, 25),
    (459, "text_smaller", "f", 2, 25),
    (768, "int4larger", "f", 2, 23),
    (769, "int4smaller", "f", 2, 23),
    (770, "int2larger", "f", 2, 21),
    (771, "int2smaller", "f", 2, 21),
    (1063, "bpchar_larger", "f", 2, 1042),
    (1064, "bpchar_smaller", "f", 2, 1042),
    (1138, "date_larger", "f", 2, 1082),
    (1139, "date_smaller", "f", 2, 1082),
    (1195, "timestamptz_smaller", "f", 2, 1184),
    (1196, "timestamptz_larger", "f", 2, 1184),
    (1197, "interval_smaller", "f", 2, 1186),
    (1198, "interval_larger", "f", 2, 1186),
    (1219, "int8inc", "f", 1, 20),
    (1236, "int8larger", "f", 2, 20),
    (1237, "int8smaller", "f", 2, 20),
    (1377, "time_larger", "f", 2, 1083),
    (1378, "time_smaller", "f", 2, 1083),
    (1379, "timetz_larger", "f", 2, 1266),
    (1380, "timetz_smaller", "f", 2, 1266),
    (1766, "numeric_smaller", "f", 2, 1700),
    (1767, "numeric_larger", "f", 2, 1700),
    (1830, "float8_avg", "f", 1, 701),
    (1831, "float8_var_samp", "f", 1, 701),
    (1832, "float8_stddev_samp", "f", 1, 701),
    (1840, "int2_sum", "f", 2, 20),
    (1841, "int4_sum", "f", 2, 20),
    (1962, "int2_avg_accum", "f", 2, 1016),
    (1963, "int4_avg_accum", "f", 2, 1016),
    (1964, "int8_avg", "f", 1, 1700),
    (1965, "oidlarger", "f", 2, 26),
    (1966, "oidsmaller", "f", 2, 26),
    (2035, "timestamp_smaller", "f", 2, 1114),
    (2036, "timestamp_larger", "f", 2, 1114),
    (2512, "float8_var_pop", "f", 1, 701),
    (2513, "float8_stddev_pop", "f", 1, 701),
    (2515, "booland_statefunc", "f", 2, 16),
    (2516, "boolor_statefunc", "f", 2, 16),
    (2804, "int8inc_any", "f", 2, 20),
    (2805, "int8inc_float8_float8", "f", 3, 20),
    (3324, "int4_avg_combine", "f", 2, 1016),
    (3546, "int8dec", "f", 1, 20),
    (3547, "int8dec_any", "f", 2, 20),
];

/// Each one's argument types, by oid.
const ARGTYPES: &[(i64, &[u32])] = &[
    (208, &[1022, 700]),
    (209, &[700, 700]),
    (211, &[700, 700]),
    (222, &[1022, 701]),
    (223, &[701, 701]),
    (224, &[701, 701]),
    (276, &[1022, 1022]),
    (458, &[25, 25]),
    (459, &[25, 25]),
    (768, &[23, 23]),
    (769, &[23, 23]),
    (770, &[21, 21]),
    (771, &[21, 21]),
    (1063, &[1042, 1042]),
    (1064, &[1042, 1042]),
    (1138, &[1082, 1082]),
    (1139, &[1082, 1082]),
    (1195, &[1184, 1184]),
    (1196, &[1184, 1184]),
    (1197, &[1186, 1186]),
    (1198, &[1186, 1186]),
    (1219, &[20]),
    (1236, &[20, 20]),
    (1237, &[20, 20]),
    (1377, &[1083, 1083]),
    (1378, &[1083, 1083]),
    (1379, &[1266, 1266]),
    (1380, &[1266, 1266]),
    (1766, &[1700, 1700]),
    (1767, &[1700, 1700]),
    (1830, &[1022]),
    (1831, &[1022]),
    (1832, &[1022]),
    (1840, &[20, 21]),
    (1841, &[20, 23]),
    (1962, &[1016, 21]),
    (1963, &[1016, 23]),
    (1964, &[1016]),
    (1965, &[26, 26]),
    (1966, &[26, 26]),
    (2035, &[1114, 1114]),
    (2036, &[1114, 1114]),
    (2512, &[1022]),
    (2513, &[1022]),
    (2515, &[16, 16]),
    (2516, &[16, 16]),
    (2804, &[20, 2276]),
    (2805, &[20, 701, 701]),
    (3324, &[1016, 1016]),
    (3546, &[20]),
    (3547, &[20, 2276]),
];

pub(super) fn argtypes(oid: i64) -> Option<&'static [u32]> {
    ARGTYPES.iter().find(|(o, _)| *o == oid).map(|(_, a)| *a)
}

/// What `name` of `n` arguments returns, when it is one of these.
pub(crate) fn return_type(name: &str, n: usize) -> Option<spg_storage::DataType> {
    let f = FUNCS
        .iter()
        .find(|f| f.1 == name && usize::try_from(f.3).ok() == Some(n))?;
    crate::conversions::type_name_to_data_type(crate::conversions::regtype_oid_to_name(f.4)?)
}

/// A type's name as a written signature has it: an array by its element's
/// (`double precision[]`).
pub(crate) fn type_name(oid: i64) -> Option<alloc::string::String> {
    let named =
        |o: i64| crate::conversions::regtype_oid_to_name(o).map(alloc::string::String::from);
    match crate::conversions::array_oid_element(oid) {
        Some(elem) => crate::conversions::regtype_oid_to_name(elem)
            .and_then(crate::conversions::type_name_to_data_type)
            .and_then(crate::eval::pg_typeof_name_for_datatype)
            .map(|e| alloc::format!("{e}[]")),
        None => named(oid),
    }
}

/// The oid of a type as written, an array by its element's: `float8[]`
/// and `double precision[]` are one.
pub(crate) fn written_type_oid(t: &str) -> Option<i64> {
    let name = |t: &str| crate::conversions::regtype_name_to_oid(&t.to_ascii_lowercase());
    match t.strip_suffix("[]") {
        Some(elem) => crate::conversions::array_oid_for_element(name(elem)?),
        None => name(t),
    }
}
