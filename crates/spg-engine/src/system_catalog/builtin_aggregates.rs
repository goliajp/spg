// CODEGEN: generated from PostgreSQL 18.6 pg_aggregate
//! The built-in aggregates' `pg_aggregate` rows, as PostgreSQL 18.6 has
//! them. A support function is its oid and the name `regproc` shows.

use spg_storage::{Row, Value};

use super::char1;

type Support = (i64, &'static str);

/// `(aggfnoid, its regproc text, aggkind, aggnumdirectargs, [aggtransfn,
/// aggfinalfn, aggcombinefn, aggserialfn, aggdeserialfn, aggmtransfn,
/// aggminvtransfn, aggmfinalfn], aggfinalextra, aggmfinalextra,
/// aggfinalmodify, aggmfinalmodify, aggsortop, aggtranstype, aggtransspace,
/// aggmtranstype, aggmtransspace, agginitval, aggminitval)`, by aggfnoid.
#[rustfmt::skip]
#[allow(clippy::type_complexity)]
const AGGREGATES: &[(i64, &str, &str, i16, [Support; 8], bool, bool, &str, &str, i64, i64, i32, i64, i32, Option<&str>, Option<&str>)] = &[
    (2050, "pg_catalog.max", "n", 0, [(515, "array_larger"), (0, "-"), (515, "array_larger"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-")], false, false, "r", "r", 1073, 2277, 0, 0, 0, None, None),
    (2051, "pg_catalog.min", "n", 0, [(516, "array_smaller"), (0, "-"), (516, "array_smaller"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-")], false, false, "r", "r", 1072, 2277, 0, 0, 0, None, None),
    (2100, "pg_catalog.avg", "n", 0, [(2746, "int8_avg_accum"), (3389, "numeric_poly_avg"), (2785, "int8_avg_combine"), (2786, "int8_avg_serialize"), (2787, "int8_avg_deserialize"), (2746, "int8_avg_accum"), (3387, "int8_avg_accum_inv"), (3389, "numeric_poly_avg")], false, false, "r", "r", 0, 2281, 48, 2281, 48, None, None),
    (2101, "pg_catalog.avg", "n", 0, [(1963, "int4_avg_accum"), (1964, "int8_avg"), (3324, "int4_avg_combine"), (0, "-"), (0, "-"), (1963, "int4_avg_accum"), (3571, "int4_avg_accum_inv"), (1964, "int8_avg")], false, false, "r", "r", 0, 1016, 0, 1016, 0, Some("{0,0}"), Some("{0,0}")),
    (2102, "pg_catalog.avg", "n", 0, [(1962, "int2_avg_accum"), (1964, "int8_avg"), (3324, "int4_avg_combine"), (0, "-"), (0, "-"), (1962, "int2_avg_accum"), (3570, "int2_avg_accum_inv"), (1964, "int8_avg")], false, false, "r", "r", 0, 1016, 0, 1016, 0, Some("{0,0}"), Some("{0,0}")),
    (2103, "pg_catalog.avg", "n", 0, [(2858, "numeric_avg_accum"), (1837, "numeric_avg"), (3337, "numeric_avg_combine"), (2740, "numeric_avg_serialize"), (2741, "numeric_avg_deserialize"), (2858, "numeric_avg_accum"), (3548, "numeric_accum_inv"), (1837, "numeric_avg")], false, false, "r", "r", 0, 2281, 128, 2281, 128, None, None),
    (2104, "pg_catalog.avg", "n", 0, [(208, "float4_accum"), (1830, "float8_avg"), (276, "float8_combine"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-")], false, false, "r", "r", 0, 1022, 0, 0, 0, Some("{0,0,0}"), None),
    (2105, "pg_catalog.avg", "n", 0, [(222, "float8_accum"), (1830, "float8_avg"), (276, "float8_combine"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-")], false, false, "r", "r", 0, 1022, 0, 0, 0, Some("{0,0,0}"), None),
    (2106, "pg_catalog.avg", "n", 0, [(1843, "interval_avg_accum"), (1844, "interval_avg"), (3325, "interval_avg_combine"), (6324, "interval_avg_serialize"), (6325, "interval_avg_deserialize"), (1843, "interval_avg_accum"), (3549, "interval_avg_accum_inv"), (1844, "interval_avg")], false, false, "r", "r", 0, 2281, 40, 2281, 40, None, None),
    (2107, "pg_catalog.sum", "n", 0, [(2746, "int8_avg_accum"), (3388, "numeric_poly_sum"), (2785, "int8_avg_combine"), (2786, "int8_avg_serialize"), (2787, "int8_avg_deserialize"), (2746, "int8_avg_accum"), (3387, "int8_avg_accum_inv"), (3388, "numeric_poly_sum")], false, false, "r", "r", 0, 2281, 48, 2281, 48, None, None),
    (2108, "pg_catalog.sum", "n", 0, [(1841, "int4_sum"), (0, "-"), (463, "int8pl"), (0, "-"), (0, "-"), (1963, "int4_avg_accum"), (3571, "int4_avg_accum_inv"), (3572, "int2int4_sum")], false, false, "r", "r", 0, 20, 0, 1016, 0, None, Some("{0,0}")),
    (2109, "pg_catalog.sum", "n", 0, [(1840, "int2_sum"), (0, "-"), (463, "int8pl"), (0, "-"), (0, "-"), (1962, "int2_avg_accum"), (3570, "int2_avg_accum_inv"), (3572, "int2int4_sum")], false, false, "r", "r", 0, 20, 0, 1016, 0, None, Some("{0,0}")),
    (2110, "pg_catalog.sum", "n", 0, [(204, "float4pl"), (0, "-"), (204, "float4pl"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-")], false, false, "r", "r", 0, 700, 0, 0, 0, None, None),
    (2111, "pg_catalog.sum", "n", 0, [(218, "float8pl"), (0, "-"), (218, "float8pl"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-")], false, false, "r", "r", 0, 701, 0, 0, 0, None, None),
    (2112, "pg_catalog.sum", "n", 0, [(894, "cash_pl"), (0, "-"), (894, "cash_pl"), (0, "-"), (0, "-"), (894, "cash_pl"), (895, "cash_mi"), (0, "-")], false, false, "r", "r", 0, 790, 0, 790, 0, None, None),
    (2113, "pg_catalog.sum", "n", 0, [(1843, "interval_avg_accum"), (6326, "interval_sum"), (3325, "interval_avg_combine"), (6324, "interval_avg_serialize"), (6325, "interval_avg_deserialize"), (1843, "interval_avg_accum"), (3549, "interval_avg_accum_inv"), (6326, "interval_sum")], false, false, "r", "r", 0, 2281, 40, 2281, 40, None, None),
    (2114, "pg_catalog.sum", "n", 0, [(2858, "numeric_avg_accum"), (3178, "numeric_sum"), (3337, "numeric_avg_combine"), (2740, "numeric_avg_serialize"), (2741, "numeric_avg_deserialize"), (2858, "numeric_avg_accum"), (3548, "numeric_accum_inv"), (3178, "numeric_sum")], false, false, "r", "r", 0, 2281, 128, 2281, 128, None, None),
    (2115, "pg_catalog.max", "n", 0, [(1236, "int8larger"), (0, "-"), (1236, "int8larger"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-")], false, false, "r", "r", 413, 20, 0, 0, 0, None, None),
    (2116, "pg_catalog.max", "n", 0, [(768, "int4larger"), (0, "-"), (768, "int4larger"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-")], false, false, "r", "r", 521, 23, 0, 0, 0, None, None),
    (2117, "pg_catalog.max", "n", 0, [(770, "int2larger"), (0, "-"), (770, "int2larger"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-")], false, false, "r", "r", 520, 21, 0, 0, 0, None, None),
    (2118, "pg_catalog.max", "n", 0, [(1965, "oidlarger"), (0, "-"), (1965, "oidlarger"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-")], false, false, "r", "r", 610, 26, 0, 0, 0, None, None),
    (2119, "pg_catalog.max", "n", 0, [(209, "float4larger"), (0, "-"), (209, "float4larger"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-")], false, false, "r", "r", 623, 700, 0, 0, 0, None, None),
    (2120, "pg_catalog.max", "n", 0, [(223, "float8larger"), (0, "-"), (223, "float8larger"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-")], false, false, "r", "r", 674, 701, 0, 0, 0, None, None),
    (2122, "pg_catalog.max", "n", 0, [(1138, "date_larger"), (0, "-"), (1138, "date_larger"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-")], false, false, "r", "r", 1097, 1082, 0, 0, 0, None, None),
    (2123, "pg_catalog.max", "n", 0, [(1377, "time_larger"), (0, "-"), (1377, "time_larger"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-")], false, false, "r", "r", 1112, 1083, 0, 0, 0, None, None),
    (2124, "pg_catalog.max", "n", 0, [(1379, "timetz_larger"), (0, "-"), (1379, "timetz_larger"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-")], false, false, "r", "r", 1554, 1266, 0, 0, 0, None, None),
    (2125, "pg_catalog.max", "n", 0, [(898, "cashlarger"), (0, "-"), (898, "cashlarger"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-")], false, false, "r", "r", 903, 790, 0, 0, 0, None, None),
    (2126, "pg_catalog.max", "n", 0, [(2036, "timestamp_larger"), (0, "-"), (2036, "timestamp_larger"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-")], false, false, "r", "r", 2064, 1114, 0, 0, 0, None, None),
    (2127, "pg_catalog.max", "n", 0, [(1196, "timestamptz_larger"), (0, "-"), (1196, "timestamptz_larger"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-")], false, false, "r", "r", 1324, 1184, 0, 0, 0, None, None),
    (2128, "pg_catalog.max", "n", 0, [(1198, "interval_larger"), (0, "-"), (1198, "interval_larger"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-")], false, false, "r", "r", 1334, 1186, 0, 0, 0, None, None),
    (2129, "pg_catalog.max", "n", 0, [(458, "text_larger"), (0, "-"), (458, "text_larger"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-")], false, false, "r", "r", 666, 25, 0, 0, 0, None, None),
    (2130, "pg_catalog.max", "n", 0, [(1767, "numeric_larger"), (0, "-"), (1767, "numeric_larger"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-")], false, false, "r", "r", 1756, 1700, 0, 0, 0, None, None),
    (2131, "pg_catalog.min", "n", 0, [(1237, "int8smaller"), (0, "-"), (1237, "int8smaller"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-")], false, false, "r", "r", 412, 20, 0, 0, 0, None, None),
    (2132, "pg_catalog.min", "n", 0, [(769, "int4smaller"), (0, "-"), (769, "int4smaller"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-")], false, false, "r", "r", 97, 23, 0, 0, 0, None, None),
    (2133, "pg_catalog.min", "n", 0, [(771, "int2smaller"), (0, "-"), (771, "int2smaller"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-")], false, false, "r", "r", 95, 21, 0, 0, 0, None, None),
    (2134, "pg_catalog.min", "n", 0, [(1966, "oidsmaller"), (0, "-"), (1966, "oidsmaller"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-")], false, false, "r", "r", 609, 26, 0, 0, 0, None, None),
    (2135, "pg_catalog.min", "n", 0, [(211, "float4smaller"), (0, "-"), (211, "float4smaller"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-")], false, false, "r", "r", 622, 700, 0, 0, 0, None, None),
    (2136, "pg_catalog.min", "n", 0, [(224, "float8smaller"), (0, "-"), (224, "float8smaller"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-")], false, false, "r", "r", 672, 701, 0, 0, 0, None, None),
    (2138, "pg_catalog.min", "n", 0, [(1139, "date_smaller"), (0, "-"), (1139, "date_smaller"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-")], false, false, "r", "r", 1095, 1082, 0, 0, 0, None, None),
    (2139, "pg_catalog.min", "n", 0, [(1378, "time_smaller"), (0, "-"), (1378, "time_smaller"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-")], false, false, "r", "r", 1110, 1083, 0, 0, 0, None, None),
    (2140, "pg_catalog.min", "n", 0, [(1380, "timetz_smaller"), (0, "-"), (1380, "timetz_smaller"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-")], false, false, "r", "r", 1552, 1266, 0, 0, 0, None, None),
    (2141, "pg_catalog.min", "n", 0, [(899, "cashsmaller"), (0, "-"), (899, "cashsmaller"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-")], false, false, "r", "r", 902, 790, 0, 0, 0, None, None),
    (2142, "pg_catalog.min", "n", 0, [(2035, "timestamp_smaller"), (0, "-"), (2035, "timestamp_smaller"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-")], false, false, "r", "r", 2062, 1114, 0, 0, 0, None, None),
    (2143, "pg_catalog.min", "n", 0, [(1195, "timestamptz_smaller"), (0, "-"), (1195, "timestamptz_smaller"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-")], false, false, "r", "r", 1322, 1184, 0, 0, 0, None, None),
    (2144, "pg_catalog.min", "n", 0, [(1197, "interval_smaller"), (0, "-"), (1197, "interval_smaller"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-")], false, false, "r", "r", 1332, 1186, 0, 0, 0, None, None),
    (2145, "pg_catalog.min", "n", 0, [(459, "text_smaller"), (0, "-"), (459, "text_smaller"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-")], false, false, "r", "r", 664, 25, 0, 0, 0, None, None),
    (2146, "pg_catalog.min", "n", 0, [(1766, "numeric_smaller"), (0, "-"), (1766, "numeric_smaller"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-")], false, false, "r", "r", 1754, 1700, 0, 0, 0, None, None),
    (2147, "pg_catalog.count", "n", 0, [(2804, "int8inc_any"), (0, "-"), (463, "int8pl"), (0, "-"), (0, "-"), (2804, "int8inc_any"), (3547, "int8dec_any"), (0, "-")], false, false, "r", "r", 0, 20, 0, 20, 0, Some("0"), Some("0")),
    (2148, "pg_catalog.variance", "n", 0, [(1836, "int8_accum"), (1838, "numeric_var_samp"), (3341, "numeric_combine"), (3335, "numeric_serialize"), (3336, "numeric_deserialize"), (1836, "int8_accum"), (3569, "int8_accum_inv"), (1838, "numeric_var_samp")], false, false, "r", "r", 0, 2281, 128, 2281, 128, None, None),
    (2149, "pg_catalog.variance", "n", 0, [(1835, "int4_accum"), (3391, "numeric_poly_var_samp"), (3338, "numeric_poly_combine"), (3339, "numeric_poly_serialize"), (3340, "numeric_poly_deserialize"), (1835, "int4_accum"), (3568, "int4_accum_inv"), (3391, "numeric_poly_var_samp")], false, false, "r", "r", 0, 2281, 48, 2281, 48, None, None),
    (2150, "pg_catalog.variance", "n", 0, [(1834, "int2_accum"), (3391, "numeric_poly_var_samp"), (3338, "numeric_poly_combine"), (3339, "numeric_poly_serialize"), (3340, "numeric_poly_deserialize"), (1834, "int2_accum"), (3567, "int2_accum_inv"), (3391, "numeric_poly_var_samp")], false, false, "r", "r", 0, 2281, 48, 2281, 48, None, None),
    (2151, "pg_catalog.variance", "n", 0, [(208, "float4_accum"), (1831, "float8_var_samp"), (276, "float8_combine"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-")], false, false, "r", "r", 0, 1022, 0, 0, 0, Some("{0,0,0}"), None),
    (2152, "pg_catalog.variance", "n", 0, [(222, "float8_accum"), (1831, "float8_var_samp"), (276, "float8_combine"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-")], false, false, "r", "r", 0, 1022, 0, 0, 0, Some("{0,0,0}"), None),
    (2153, "pg_catalog.variance", "n", 0, [(1833, "numeric_accum"), (1838, "numeric_var_samp"), (3341, "numeric_combine"), (3335, "numeric_serialize"), (3336, "numeric_deserialize"), (1833, "numeric_accum"), (3548, "numeric_accum_inv"), (1838, "numeric_var_samp")], false, false, "r", "r", 0, 2281, 128, 2281, 128, None, None),
    (2154, "pg_catalog.stddev", "n", 0, [(1836, "int8_accum"), (1839, "numeric_stddev_samp"), (3341, "numeric_combine"), (3335, "numeric_serialize"), (3336, "numeric_deserialize"), (1836, "int8_accum"), (3569, "int8_accum_inv"), (1839, "numeric_stddev_samp")], false, false, "r", "r", 0, 2281, 128, 2281, 128, None, None),
    (2155, "pg_catalog.stddev", "n", 0, [(1835, "int4_accum"), (3393, "numeric_poly_stddev_samp"), (3338, "numeric_poly_combine"), (3339, "numeric_poly_serialize"), (3340, "numeric_poly_deserialize"), (1835, "int4_accum"), (3568, "int4_accum_inv"), (3393, "numeric_poly_stddev_samp")], false, false, "r", "r", 0, 2281, 48, 2281, 48, None, None),
    (2156, "pg_catalog.stddev", "n", 0, [(1834, "int2_accum"), (3393, "numeric_poly_stddev_samp"), (3338, "numeric_poly_combine"), (3339, "numeric_poly_serialize"), (3340, "numeric_poly_deserialize"), (1834, "int2_accum"), (3567, "int2_accum_inv"), (3393, "numeric_poly_stddev_samp")], false, false, "r", "r", 0, 2281, 48, 2281, 48, None, None),
    (2157, "pg_catalog.stddev", "n", 0, [(208, "float4_accum"), (1832, "float8_stddev_samp"), (276, "float8_combine"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-")], false, false, "r", "r", 0, 1022, 0, 0, 0, Some("{0,0,0}"), None),
    (2158, "pg_catalog.stddev", "n", 0, [(222, "float8_accum"), (1832, "float8_stddev_samp"), (276, "float8_combine"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-")], false, false, "r", "r", 0, 1022, 0, 0, 0, Some("{0,0,0}"), None),
    (2159, "pg_catalog.stddev", "n", 0, [(1833, "numeric_accum"), (1839, "numeric_stddev_samp"), (3341, "numeric_combine"), (3335, "numeric_serialize"), (3336, "numeric_deserialize"), (1833, "numeric_accum"), (3548, "numeric_accum_inv"), (1839, "numeric_stddev_samp")], false, false, "r", "r", 0, 2281, 128, 2281, 128, None, None),
    (2236, "pg_catalog.bit_and", "n", 0, [(1892, "int2and"), (0, "-"), (1892, "int2and"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-")], false, false, "r", "r", 0, 21, 0, 0, 0, None, None),
    (2237, "pg_catalog.bit_or", "n", 0, [(1893, "int2or"), (0, "-"), (1893, "int2or"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-")], false, false, "r", "r", 0, 21, 0, 0, 0, None, None),
    (2238, "pg_catalog.bit_and", "n", 0, [(1898, "int4and"), (0, "-"), (1898, "int4and"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-")], false, false, "r", "r", 0, 23, 0, 0, 0, None, None),
    (2239, "pg_catalog.bit_or", "n", 0, [(1899, "int4or"), (0, "-"), (1899, "int4or"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-")], false, false, "r", "r", 0, 23, 0, 0, 0, None, None),
    (2240, "pg_catalog.bit_and", "n", 0, [(1904, "int8and"), (0, "-"), (1904, "int8and"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-")], false, false, "r", "r", 0, 20, 0, 0, 0, None, None),
    (2241, "pg_catalog.bit_or", "n", 0, [(1905, "int8or"), (0, "-"), (1905, "int8or"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-")], false, false, "r", "r", 0, 20, 0, 0, 0, None, None),
    (2242, "pg_catalog.bit_and", "n", 0, [(1673, "bitand"), (0, "-"), (1673, "bitand"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-")], false, false, "r", "r", 0, 1560, 0, 0, 0, None, None),
    (2243, "pg_catalog.bit_or", "n", 0, [(1674, "bitor"), (0, "-"), (1674, "bitor"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-")], false, false, "r", "r", 0, 1560, 0, 0, 0, None, None),
    (2244, "pg_catalog.max", "n", 0, [(1063, "bpchar_larger"), (0, "-"), (1063, "bpchar_larger"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-")], false, false, "r", "r", 1060, 1042, 0, 0, 0, None, None),
    (2245, "pg_catalog.min", "n", 0, [(1064, "bpchar_smaller"), (0, "-"), (1064, "bpchar_smaller"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-")], false, false, "r", "r", 1058, 1042, 0, 0, 0, None, None),
    (2335, "pg_catalog.array_agg", "n", 0, [(2333, "array_agg_transfn"), (2334, "array_agg_finalfn"), (6293, "array_agg_combine"), (6294, "array_agg_serialize"), (6295, "array_agg_deserialize"), (0, "-"), (0, "-"), (0, "-")], true, false, "r", "r", 0, 2281, 0, 0, 0, None, None),
    (2517, "bool_and", "n", 0, [(2515, "booland_statefunc"), (0, "-"), (2515, "booland_statefunc"), (0, "-"), (0, "-"), (3496, "bool_accum"), (3497, "bool_accum_inv"), (3498, "bool_alltrue")], false, false, "r", "r", 58, 16, 0, 2281, 16, None, None),
    (2518, "bool_or", "n", 0, [(2516, "boolor_statefunc"), (0, "-"), (2516, "boolor_statefunc"), (0, "-"), (0, "-"), (3496, "bool_accum"), (3497, "bool_accum_inv"), (3499, "bool_anytrue")], false, false, "r", "r", 59, 16, 0, 2281, 16, None, None),
    (2519, "every", "n", 0, [(2515, "booland_statefunc"), (0, "-"), (2515, "booland_statefunc"), (0, "-"), (0, "-"), (3496, "bool_accum"), (3497, "bool_accum_inv"), (3498, "bool_alltrue")], false, false, "r", "r", 58, 16, 0, 2281, 16, None, None),
    (2641, "pg_catalog.var_samp", "n", 0, [(1836, "int8_accum"), (1838, "numeric_var_samp"), (3341, "numeric_combine"), (3335, "numeric_serialize"), (3336, "numeric_deserialize"), (1836, "int8_accum"), (3569, "int8_accum_inv"), (1838, "numeric_var_samp")], false, false, "r", "r", 0, 2281, 128, 2281, 128, None, None),
    (2642, "pg_catalog.var_samp", "n", 0, [(1835, "int4_accum"), (3391, "numeric_poly_var_samp"), (3338, "numeric_poly_combine"), (3339, "numeric_poly_serialize"), (3340, "numeric_poly_deserialize"), (1835, "int4_accum"), (3568, "int4_accum_inv"), (3391, "numeric_poly_var_samp")], false, false, "r", "r", 0, 2281, 48, 2281, 48, None, None),
    (2643, "pg_catalog.var_samp", "n", 0, [(1834, "int2_accum"), (3391, "numeric_poly_var_samp"), (3338, "numeric_poly_combine"), (3339, "numeric_poly_serialize"), (3340, "numeric_poly_deserialize"), (1834, "int2_accum"), (3567, "int2_accum_inv"), (3391, "numeric_poly_var_samp")], false, false, "r", "r", 0, 2281, 48, 2281, 48, None, None),
    (2644, "pg_catalog.var_samp", "n", 0, [(208, "float4_accum"), (1831, "float8_var_samp"), (276, "float8_combine"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-")], false, false, "r", "r", 0, 1022, 0, 0, 0, Some("{0,0,0}"), None),
    (2645, "pg_catalog.var_samp", "n", 0, [(222, "float8_accum"), (1831, "float8_var_samp"), (276, "float8_combine"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-")], false, false, "r", "r", 0, 1022, 0, 0, 0, Some("{0,0,0}"), None),
    (2646, "pg_catalog.var_samp", "n", 0, [(1833, "numeric_accum"), (1838, "numeric_var_samp"), (3341, "numeric_combine"), (3335, "numeric_serialize"), (3336, "numeric_deserialize"), (1833, "numeric_accum"), (3548, "numeric_accum_inv"), (1838, "numeric_var_samp")], false, false, "r", "r", 0, 2281, 128, 2281, 128, None, None),
    (2712, "pg_catalog.stddev_samp", "n", 0, [(1836, "int8_accum"), (1839, "numeric_stddev_samp"), (3341, "numeric_combine"), (3335, "numeric_serialize"), (3336, "numeric_deserialize"), (1836, "int8_accum"), (3569, "int8_accum_inv"), (1839, "numeric_stddev_samp")], false, false, "r", "r", 0, 2281, 128, 2281, 128, None, None),
    (2713, "pg_catalog.stddev_samp", "n", 0, [(1835, "int4_accum"), (3393, "numeric_poly_stddev_samp"), (3338, "numeric_poly_combine"), (3339, "numeric_poly_serialize"), (3340, "numeric_poly_deserialize"), (1835, "int4_accum"), (3568, "int4_accum_inv"), (3393, "numeric_poly_stddev_samp")], false, false, "r", "r", 0, 2281, 48, 2281, 48, None, None),
    (2714, "pg_catalog.stddev_samp", "n", 0, [(1834, "int2_accum"), (3393, "numeric_poly_stddev_samp"), (3338, "numeric_poly_combine"), (3339, "numeric_poly_serialize"), (3340, "numeric_poly_deserialize"), (1834, "int2_accum"), (3567, "int2_accum_inv"), (3393, "numeric_poly_stddev_samp")], false, false, "r", "r", 0, 2281, 48, 2281, 48, None, None),
    (2715, "pg_catalog.stddev_samp", "n", 0, [(208, "float4_accum"), (1832, "float8_stddev_samp"), (276, "float8_combine"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-")], false, false, "r", "r", 0, 1022, 0, 0, 0, Some("{0,0,0}"), None),
    (2716, "pg_catalog.stddev_samp", "n", 0, [(222, "float8_accum"), (1832, "float8_stddev_samp"), (276, "float8_combine"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-")], false, false, "r", "r", 0, 1022, 0, 0, 0, Some("{0,0,0}"), None),
    (2717, "pg_catalog.stddev_samp", "n", 0, [(1833, "numeric_accum"), (1839, "numeric_stddev_samp"), (3341, "numeric_combine"), (3335, "numeric_serialize"), (3336, "numeric_deserialize"), (1833, "numeric_accum"), (3548, "numeric_accum_inv"), (1839, "numeric_stddev_samp")], false, false, "r", "r", 0, 2281, 128, 2281, 128, None, None),
    (2718, "pg_catalog.var_pop", "n", 0, [(1836, "int8_accum"), (2514, "numeric_var_pop"), (3341, "numeric_combine"), (3335, "numeric_serialize"), (3336, "numeric_deserialize"), (1836, "int8_accum"), (3569, "int8_accum_inv"), (2514, "numeric_var_pop")], false, false, "r", "r", 0, 2281, 128, 2281, 128, None, None),
    (2719, "pg_catalog.var_pop", "n", 0, [(1835, "int4_accum"), (3390, "numeric_poly_var_pop"), (3338, "numeric_poly_combine"), (3339, "numeric_poly_serialize"), (3340, "numeric_poly_deserialize"), (1835, "int4_accum"), (3568, "int4_accum_inv"), (3390, "numeric_poly_var_pop")], false, false, "r", "r", 0, 2281, 48, 2281, 48, None, None),
    (2720, "pg_catalog.var_pop", "n", 0, [(1834, "int2_accum"), (3390, "numeric_poly_var_pop"), (3338, "numeric_poly_combine"), (3339, "numeric_poly_serialize"), (3340, "numeric_poly_deserialize"), (1834, "int2_accum"), (3567, "int2_accum_inv"), (3390, "numeric_poly_var_pop")], false, false, "r", "r", 0, 2281, 48, 2281, 48, None, None),
    (2721, "pg_catalog.var_pop", "n", 0, [(208, "float4_accum"), (2512, "float8_var_pop"), (276, "float8_combine"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-")], false, false, "r", "r", 0, 1022, 0, 0, 0, Some("{0,0,0}"), None),
    (2722, "pg_catalog.var_pop", "n", 0, [(222, "float8_accum"), (2512, "float8_var_pop"), (276, "float8_combine"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-")], false, false, "r", "r", 0, 1022, 0, 0, 0, Some("{0,0,0}"), None),
    (2723, "pg_catalog.var_pop", "n", 0, [(1833, "numeric_accum"), (2514, "numeric_var_pop"), (3341, "numeric_combine"), (3335, "numeric_serialize"), (3336, "numeric_deserialize"), (1833, "numeric_accum"), (3548, "numeric_accum_inv"), (2514, "numeric_var_pop")], false, false, "r", "r", 0, 2281, 128, 2281, 128, None, None),
    (2724, "pg_catalog.stddev_pop", "n", 0, [(1836, "int8_accum"), (2596, "numeric_stddev_pop"), (3341, "numeric_combine"), (3335, "numeric_serialize"), (3336, "numeric_deserialize"), (1836, "int8_accum"), (3569, "int8_accum_inv"), (2596, "numeric_stddev_pop")], false, false, "r", "r", 0, 2281, 128, 2281, 128, None, None),
    (2725, "pg_catalog.stddev_pop", "n", 0, [(1835, "int4_accum"), (3392, "numeric_poly_stddev_pop"), (3338, "numeric_poly_combine"), (3339, "numeric_poly_serialize"), (3340, "numeric_poly_deserialize"), (1835, "int4_accum"), (3568, "int4_accum_inv"), (3392, "numeric_poly_stddev_pop")], false, false, "r", "r", 0, 2281, 48, 2281, 48, None, None),
    (2726, "pg_catalog.stddev_pop", "n", 0, [(1834, "int2_accum"), (3392, "numeric_poly_stddev_pop"), (3338, "numeric_poly_combine"), (3339, "numeric_poly_serialize"), (3340, "numeric_poly_deserialize"), (1834, "int2_accum"), (3567, "int2_accum_inv"), (3392, "numeric_poly_stddev_pop")], false, false, "r", "r", 0, 2281, 48, 2281, 48, None, None),
    (2727, "pg_catalog.stddev_pop", "n", 0, [(208, "float4_accum"), (2513, "float8_stddev_pop"), (276, "float8_combine"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-")], false, false, "r", "r", 0, 1022, 0, 0, 0, Some("{0,0,0}"), None),
    (2728, "pg_catalog.stddev_pop", "n", 0, [(222, "float8_accum"), (2513, "float8_stddev_pop"), (276, "float8_combine"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-")], false, false, "r", "r", 0, 1022, 0, 0, 0, Some("{0,0,0}"), None),
    (2729, "pg_catalog.stddev_pop", "n", 0, [(1833, "numeric_accum"), (2596, "numeric_stddev_pop"), (3341, "numeric_combine"), (3335, "numeric_serialize"), (3336, "numeric_deserialize"), (1833, "numeric_accum"), (3548, "numeric_accum_inv"), (2596, "numeric_stddev_pop")], false, false, "r", "r", 0, 2281, 128, 2281, 128, None, None),
    (2797, "pg_catalog.max", "n", 0, [(2795, "tidlarger"), (0, "-"), (2795, "tidlarger"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-")], false, false, "r", "r", 2800, 27, 0, 0, 0, None, None),
    (2798, "pg_catalog.min", "n", 0, [(2796, "tidsmaller"), (0, "-"), (2796, "tidsmaller"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-")], false, false, "r", "r", 2799, 27, 0, 0, 0, None, None),
    (2803, "pg_catalog.count", "n", 0, [(1219, "int8inc"), (0, "-"), (463, "int8pl"), (0, "-"), (0, "-"), (1219, "int8inc"), (3546, "int8dec"), (0, "-")], false, false, "r", "r", 0, 20, 0, 20, 0, Some("0"), Some("0")),
    (2818, "regr_count", "n", 0, [(2805, "int8inc_float8_float8"), (0, "-"), (463, "int8pl"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-")], false, false, "r", "r", 0, 20, 0, 0, 0, Some("0"), None),
    (2819, "regr_sxx", "n", 0, [(2806, "float8_regr_accum"), (2807, "float8_regr_sxx"), (3342, "float8_regr_combine"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-")], false, false, "r", "r", 0, 1022, 0, 0, 0, Some("{0,0,0,0,0,0}"), None),
    (2820, "regr_syy", "n", 0, [(2806, "float8_regr_accum"), (2808, "float8_regr_syy"), (3342, "float8_regr_combine"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-")], false, false, "r", "r", 0, 1022, 0, 0, 0, Some("{0,0,0,0,0,0}"), None),
    (2821, "regr_sxy", "n", 0, [(2806, "float8_regr_accum"), (2809, "float8_regr_sxy"), (3342, "float8_regr_combine"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-")], false, false, "r", "r", 0, 1022, 0, 0, 0, Some("{0,0,0,0,0,0}"), None),
    (2822, "regr_avgx", "n", 0, [(2806, "float8_regr_accum"), (2810, "float8_regr_avgx"), (3342, "float8_regr_combine"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-")], false, false, "r", "r", 0, 1022, 0, 0, 0, Some("{0,0,0,0,0,0}"), None),
    (2823, "regr_avgy", "n", 0, [(2806, "float8_regr_accum"), (2811, "float8_regr_avgy"), (3342, "float8_regr_combine"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-")], false, false, "r", "r", 0, 1022, 0, 0, 0, Some("{0,0,0,0,0,0}"), None),
    (2824, "regr_r2", "n", 0, [(2806, "float8_regr_accum"), (2812, "float8_regr_r2"), (3342, "float8_regr_combine"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-")], false, false, "r", "r", 0, 1022, 0, 0, 0, Some("{0,0,0,0,0,0}"), None),
    (2825, "regr_slope", "n", 0, [(2806, "float8_regr_accum"), (2813, "float8_regr_slope"), (3342, "float8_regr_combine"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-")], false, false, "r", "r", 0, 1022, 0, 0, 0, Some("{0,0,0,0,0,0}"), None),
    (2826, "regr_intercept", "n", 0, [(2806, "float8_regr_accum"), (2814, "float8_regr_intercept"), (3342, "float8_regr_combine"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-")], false, false, "r", "r", 0, 1022, 0, 0, 0, Some("{0,0,0,0,0,0}"), None),
    (2827, "covar_pop", "n", 0, [(2806, "float8_regr_accum"), (2815, "float8_covar_pop"), (3342, "float8_regr_combine"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-")], false, false, "r", "r", 0, 1022, 0, 0, 0, Some("{0,0,0,0,0,0}"), None),
    (2828, "covar_samp", "n", 0, [(2806, "float8_regr_accum"), (2816, "float8_covar_samp"), (3342, "float8_regr_combine"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-")], false, false, "r", "r", 0, 1022, 0, 0, 0, Some("{0,0,0,0,0,0}"), None),
    (2829, "corr", "n", 0, [(2806, "float8_regr_accum"), (2817, "float8_corr"), (3342, "float8_regr_combine"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-")], false, false, "r", "r", 0, 1022, 0, 0, 0, Some("{0,0,0,0,0,0}"), None),
    (2901, "xmlagg", "n", 0, [(2900, "xmlconcat2"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-")], false, false, "r", "r", 0, 142, 0, 0, 0, None, None),
    (3175, "json_agg", "n", 0, [(3173, "json_agg_transfn"), (3174, "json_agg_finalfn"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-")], false, false, "r", "r", 0, 2281, 0, 0, 0, None, None),
    (3197, "json_object_agg", "n", 0, [(3180, "json_object_agg_transfn"), (3196, "json_object_agg_finalfn"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-")], false, false, "r", "r", 0, 2281, 0, 0, 0, None, None),
    (3267, "jsonb_agg", "n", 0, [(3265, "jsonb_agg_transfn"), (3266, "jsonb_agg_finalfn"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-")], false, false, "r", "r", 0, 2281, 0, 0, 0, None, None),
    (3270, "jsonb_object_agg", "n", 0, [(3268, "jsonb_object_agg_transfn"), (3269, "jsonb_object_agg_finalfn"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-")], false, false, "r", "r", 0, 2281, 0, 0, 0, None, None),
    (3526, "pg_catalog.max", "n", 0, [(3525, "enum_larger"), (0, "-"), (3525, "enum_larger"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-")], false, false, "r", "r", 3519, 3500, 0, 0, 0, None, None),
    (3527, "pg_catalog.min", "n", 0, [(3524, "enum_smaller"), (0, "-"), (3524, "enum_smaller"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-")], false, false, "r", "r", 3518, 3500, 0, 0, 0, None, None),
    (3538, "pg_catalog.string_agg", "n", 0, [(3535, "string_agg_transfn"), (3536, "string_agg_finalfn"), (6299, "string_agg_combine"), (6300, "string_agg_serialize"), (6301, "string_agg_deserialize"), (0, "-"), (0, "-"), (0, "-")], false, false, "r", "r", 0, 2281, 0, 0, 0, None, None),
    (3545, "pg_catalog.string_agg", "n", 0, [(3543, "bytea_string_agg_transfn"), (3544, "bytea_string_agg_finalfn"), (6299, "string_agg_combine"), (6300, "string_agg_serialize"), (6301, "string_agg_deserialize"), (0, "-"), (0, "-"), (0, "-")], false, false, "r", "r", 0, 2281, 0, 0, 0, None, None),
    (3564, "pg_catalog.max", "n", 0, [(3562, "network_larger"), (0, "-"), (3562, "network_larger"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-")], false, false, "r", "r", 1205, 869, 0, 0, 0, None, None),
    (3565, "pg_catalog.min", "n", 0, [(3563, "network_smaller"), (0, "-"), (3563, "network_smaller"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-")], false, false, "r", "r", 1203, 869, 0, 0, 0, None, None),
    (3972, "pg_catalog.percentile_disc", "o", 1, [(3970, "ordered_set_transition"), (3973, "percentile_disc_final"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-")], true, false, "s", "s", 0, 2281, 0, 0, 0, None, None),
    (3974, "pg_catalog.percentile_cont", "o", 1, [(3970, "ordered_set_transition"), (3975, "percentile_cont_float8_final"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-")], false, false, "s", "s", 0, 2281, 0, 0, 0, None, None),
    (3976, "pg_catalog.percentile_cont", "o", 1, [(3970, "ordered_set_transition"), (3977, "percentile_cont_interval_final"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-")], false, false, "s", "s", 0, 2281, 0, 0, 0, None, None),
    (3978, "pg_catalog.percentile_disc", "o", 1, [(3970, "ordered_set_transition"), (3979, "percentile_disc_multi_final"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-")], true, false, "s", "s", 0, 2281, 0, 0, 0, None, None),
    (3980, "pg_catalog.percentile_cont", "o", 1, [(3970, "ordered_set_transition"), (3981, "percentile_cont_float8_multi_final"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-")], false, false, "s", "s", 0, 2281, 0, 0, 0, None, None),
    (3982, "pg_catalog.percentile_cont", "o", 1, [(3970, "ordered_set_transition"), (3983, "percentile_cont_interval_multi_final"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-")], false, false, "s", "s", 0, 2281, 0, 0, 0, None, None),
    (3984, "mode", "o", 0, [(3970, "ordered_set_transition"), (3985, "mode_final"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-")], true, false, "s", "s", 0, 2281, 0, 0, 0, None, None),
    (3986, "pg_catalog.rank", "h", 1, [(3971, "ordered_set_transition_multi"), (3987, "rank_final"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-")], true, false, "w", "w", 0, 2281, 0, 0, 0, None, None),
    (3988, "pg_catalog.percent_rank", "h", 1, [(3971, "ordered_set_transition_multi"), (3989, "percent_rank_final"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-")], true, false, "w", "w", 0, 2281, 0, 0, 0, None, None),
    (3990, "pg_catalog.cume_dist", "h", 1, [(3971, "ordered_set_transition_multi"), (3991, "cume_dist_final"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-")], true, false, "w", "w", 0, 2281, 0, 0, 0, None, None),
    (3992, "pg_catalog.dense_rank", "h", 1, [(3971, "ordered_set_transition_multi"), (3993, "dense_rank_final"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-")], true, false, "w", "w", 0, 2281, 0, 0, 0, None, None),
    (4053, "pg_catalog.array_agg", "n", 0, [(4051, "array_agg_array_transfn"), (4052, "array_agg_array_finalfn"), (6296, "array_agg_array_combine"), (6297, "array_agg_array_serialize"), (6298, "array_agg_array_deserialize"), (0, "-"), (0, "-"), (0, "-")], true, false, "r", "r", 0, 2281, 0, 0, 0, None, None),
    (4189, "pg_catalog.max", "n", 0, [(4187, "pg_lsn_larger"), (0, "-"), (4187, "pg_lsn_larger"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-")], false, false, "r", "r", 3225, 3220, 0, 0, 0, None, None),
    (4190, "pg_catalog.min", "n", 0, [(4188, "pg_lsn_smaller"), (0, "-"), (4188, "pg_lsn_smaller"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-")], false, false, "r", "r", 3224, 3220, 0, 0, 0, None, None),
    (4301, "pg_catalog.range_agg", "n", 0, [(4299, "range_agg_transfn"), (4300, "range_agg_finalfn"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-")], true, false, "r", "r", 0, 2281, 0, 0, 0, None, None),
    (4389, "pg_catalog.range_intersect_agg", "n", 0, [(4388, "multirange_intersect_agg_transfn"), (0, "-"), (4388, "multirange_intersect_agg_transfn"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-")], false, false, "r", "r", 0, 4537, 0, 0, 0, None, None),
    (4450, "pg_catalog.range_intersect_agg", "n", 0, [(4401, "range_intersect_agg_transfn"), (0, "-"), (4401, "range_intersect_agg_transfn"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-")], false, false, "r", "r", 0, 3831, 0, 0, 0, None, None),
    (5099, "pg_catalog.max", "n", 0, [(5097, "xid8_larger"), (0, "-"), (5097, "xid8_larger"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-")], false, false, "r", "r", 5074, 5069, 0, 0, 0, None, None),
    (5100, "pg_catalog.min", "n", 0, [(5098, "xid8_smaller"), (0, "-"), (5098, "xid8_smaller"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-")], false, false, "r", "r", 5073, 5069, 0, 0, 0, None, None),
    (6164, "pg_catalog.bit_xor", "n", 0, [(1894, "int2xor"), (0, "-"), (1894, "int2xor"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-")], false, false, "r", "r", 0, 21, 0, 0, 0, None, None),
    (6165, "pg_catalog.bit_xor", "n", 0, [(1900, "int4xor"), (0, "-"), (1900, "int4xor"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-")], false, false, "r", "r", 0, 23, 0, 0, 0, None, None),
    (6166, "pg_catalog.bit_xor", "n", 0, [(1906, "int8xor"), (0, "-"), (1906, "int8xor"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-")], false, false, "r", "r", 0, 20, 0, 0, 0, None, None),
    (6167, "pg_catalog.bit_xor", "n", 0, [(1675, "bitxor"), (0, "-"), (1675, "bitxor"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-")], false, false, "r", "r", 0, 1560, 0, 0, 0, None, None),
    (6227, "pg_catalog.range_agg", "n", 0, [(6225, "multirange_agg_transfn"), (6226, "multirange_agg_finalfn"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-")], true, false, "r", "r", 0, 2281, 0, 0, 0, None, None),
    (6276, "json_agg_strict", "n", 0, [(6275, "json_agg_strict_transfn"), (3174, "json_agg_finalfn"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-")], false, false, "r", "r", 0, 2281, 0, 0, 0, None, None),
    (6280, "json_object_agg_strict", "n", 0, [(6277, "json_object_agg_strict_transfn"), (3196, "json_object_agg_finalfn"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-")], false, false, "r", "r", 0, 2281, 0, 0, 0, None, None),
    (6281, "json_object_agg_unique", "n", 0, [(6278, "json_object_agg_unique_transfn"), (3196, "json_object_agg_finalfn"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-")], false, false, "r", "r", 0, 2281, 0, 0, 0, None, None),
    (6282, "json_object_agg_unique_strict", "n", 0, [(6279, "json_object_agg_unique_strict_transfn"), (3196, "json_object_agg_finalfn"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-")], false, false, "r", "r", 0, 2281, 0, 0, 0, None, None),
    (6284, "jsonb_agg_strict", "n", 0, [(6283, "jsonb_agg_strict_transfn"), (3266, "jsonb_agg_finalfn"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-")], false, false, "r", "r", 0, 2281, 0, 0, 0, None, None),
    (6288, "jsonb_object_agg_strict", "n", 0, [(6285, "jsonb_object_agg_strict_transfn"), (3269, "jsonb_object_agg_finalfn"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-")], false, false, "r", "r", 0, 2281, 0, 0, 0, None, None),
    (6289, "jsonb_object_agg_unique", "n", 0, [(6286, "jsonb_object_agg_unique_transfn"), (3269, "jsonb_object_agg_finalfn"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-")], false, false, "r", "r", 0, 2281, 0, 0, 0, None, None),
    (6290, "jsonb_object_agg_unique_strict", "n", 0, [(6287, "jsonb_object_agg_unique_strict_transfn"), (3269, "jsonb_object_agg_finalfn"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-")], false, false, "r", "r", 0, 2281, 0, 0, 0, None, None),
    (6291, "any_value", "n", 0, [(6292, "any_value_transfn"), (0, "-"), (6292, "any_value_transfn"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-")], false, false, "r", "r", 0, 2283, 0, 0, 0, None, None),
    (6373, "pg_catalog.max", "n", 0, [(6375, "record_larger"), (0, "-"), (6375, "record_larger"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-")], false, false, "r", "r", 2991, 2249, 0, 0, 0, None, None),
    (6374, "pg_catalog.min", "n", 0, [(6376, "record_smaller"), (0, "-"), (6376, "record_smaller"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-")], false, false, "r", "r", 2990, 2249, 0, 0, 0, None, None),
    (6395, "pg_catalog.max", "n", 0, [(6393, "bytea_larger"), (0, "-"), (6393, "bytea_larger"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-")], false, false, "r", "r", 1959, 17, 0, 0, 0, None, None),
    (6396, "pg_catalog.min", "n", 0, [(6394, "bytea_smaller"), (0, "-"), (6394, "bytea_smaller"), (0, "-"), (0, "-"), (0, "-"), (0, "-"), (0, "-")], false, false, "r", "r", 1957, 17, 0, 0, 0, None, None),
];

/// One `pg_aggregate` row per built-in aggregate `pg_proc` lists, in
/// `synth_pg_aggregate`'s columns.
pub(super) fn rows() -> impl Iterator<Item = Row<'static>> {
    let listed: alloc::collections::BTreeSet<i64> = (super::builtin_routines())
        .filter(|p| p.2 == "a")
        .map(|p| p.0)
        .collect();
    AGGREGATES
        .iter()
        .filter(move |a| listed.contains(&a.0))
        .map(|a| {
            let mut row = alloc::vec![
                Value::RegProc(a.0, a.1.into()),
                char1(a.2),
                Value::SmallInt(a.3)
            ];
            row.extend(
                a.4.iter()
                    .map(|(oid, name)| Value::RegProc(*oid, (*name).into())),
            );
            row.extend([Value::Bool(a.5), Value::Bool(a.6), char1(a.7), char1(a.8)]);
            row.extend([Value::BigInt(a.9), Value::BigInt(a.10), Value::Int(a.11)]);
            row.extend([Value::BigInt(a.12), Value::Int(a.13)]);
            let text = |t: Option<&str>| {
                t.map_or(Value::Null, |t| Value::text(alloc::string::String::from(t)))
            };
            row.extend([text(a.14), text(a.15)]);
            Row::new(row)
        })
}
