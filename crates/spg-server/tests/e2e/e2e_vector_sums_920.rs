//! 9.2.0 — pgvector's distances over long vectors, summed in single
//! precision in the order and with the rounding pgvector's x86-64 build
//! uses, as PostgreSQL 18.6 with pgvector 0.8.7 prints them. SPG summed
//! in double precision, so the last digits differed.

use crate::common;
use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::{ok, unique_dir};

const A12: &str = "[1.106956,-1.803951,-0.149146,-1.927883,-2.9354,-0.166803,1.285026,\
                   -1.925407,-1.36587,-0.925563,1.183869,0.122538]";
const B12: &str = "[0.686686,1.537241,-0.638903,1.751593,2.437422,-2.476742,2.595623,\
                   1.334263,-2.22054,-0.278783,0.753289,2.459792]";
const A37: &str = "[-0.156497,-1.117734,-0.348836,1.873834,0.419817,0.655721,2.922055,\
                   -1.659586,-1.663629,0.71817,-2.098657,2.785477,-0.952539,-0.359712,\
                   -0.412994,1.965993,2.492053,1.062063,-1.971593,-0.86899,1.238361,\
                   -1.703509,2.296174,2.233663,-1.641015,-0.814349,-1.627471,1.311383,\
                   -2.717348,1.174195,-2.624127,2.046708,0.259462,0.49902,-2.428706,\
                   -2.734511,-0.881501]";
const B37: &str = "[2.908286,0.600621,2.173717,-2.624102,-2.388932,-2.874555,1.181849,\
                   -1.94163,-1.364021,1.002161,1.172993,-1.065574,-0.195285,-1.26573,\
                   0.368002,-0.864767,-0.84,-1.506726,-1.247006,-1.434345,-2.902619,\
                   -1.137576,0.552155,-1.387982,-2.322176,2.076143,-0.185511,0.070664,\
                   -1.128678,2.322514,1.524275,0.735837,0.95651,1.154292,0.002841,\
                   -0.521034,-0.659976]";

#[test]
fn long_vectors_sum_in_pgvector_s_lanes() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = common::ChildGuard(child);
    ok(&mut s, "create extension if not exists vector");
    ok(&mut s, "create table lv (k int, a vector, b vector)");
    ok(
        &mut s,
        &format!("insert into lv values (12, '{A12}', '{B12}'), (37, '{A37}', '{B37}')"),
    );
    let sql = "select k, l2_distance(a, b), inner_product(a, b), cosine_distance(a, b), \
               l1_distance(a, b), vector_norm(a), l2_distance(a::halfvec, b::halfvec), \
               inner_product(a::halfvec, b::halfvec), cosine_distance(a::halfvec, b::halfvec), \
               l1_distance(a::halfvec, b::halfvec), l2_norm(a::halfvec) from lv order by k";
    assert_eq!(
        ok(&mut s, sql),
        [
            "12|8.857859648429159|-6.785575866699219|1.2129172118778684|24.453006744384766|\
             5.134226128378383|8.857713654579461|-6.7845964431762695|1.2128845198465037|\
             24.4521484375|5.134509347561481",
            "37|14.045569235054831|-1.5045711994171143|1.0155550040098391|71.07905578613281|\
             10.297294436198401|14.046407350217429|-1.511523962020874|1.0156261254336676|\
             71.08230590820312|10.297600484711065",
        ]
    );
}

#[test]
fn sums_round_where_pgvector_s_round() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = common::ChildGuard(child);
    ok(&mut s, "create extension if not exists vector");
    // each answer differs in its last digits under another order or rounding:
    // a multiply-add rounded twice, a halfvec's L1 in four lanes or a vector's,
    // a norm's lanes paired differently or run in order, an unclamped cosine
    for (sql, want) in [
        (
            "select l2_distance('[-3924.6,972.37,-6191.7,525.87,65.573,59559,643.8,-291.23,\
             597.79]'::vector, '[-82.191,4780.8,-75.796,-4611.2,4422.9,5358.5,-18369,3.419,\
             -95505]')",
            "112459.15937797152",
        ),
        (
            "select l1_distance('[-0.17041016,-9.5,0.25976563,-356.5,1683,11.546875,\
             -0.55078125,27.25]'::halfvec, '[-551,0.29492188,1635,51,-397,0.048583984,\
             -45.3125,0.045410156]'::halfvec)",
            "4766.3291015625",
        ),
        (
            "select l1_distance('[-159.5,7.6914063,2.0371094,-322,7.96875,-0.11425781,\
             1.8632813,-13.84375,0.44921875,-0.75390625,18.375,0.17285156,-3.6640625,-227.25,\
             0.25610352,14.21875,3.9589844,-29.375,6.734375,7.7265625,0.5732422]'::halfvec, \
             '[0.06640625,-4.7773438,-1.234375,1.1660156,-18.203125,29.671875,-1170,\
             -0.46484375,-228.25,0.5083008,-188.375,-212.5,-1616,372.5,545,3.3710938,-662.5,\
             15.8046875,206.5,-30.046875,154]'::halfvec)",
            "6259.3388671875",
        ),
        (
            "select vector_norm('[0.00020422999,-801210000,-988.16003,682.85004]')",
            "801209984.0009004",
        ),
        (
            "select l2_norm('[-0.02217102,-0.0005950928,-8320,-7.578125,-3040]'::halfvec)",
            "8857.993984445373",
        ),
        (
            "select cosine_distance('[-5359.2,-8273.1]'::vector, '[-16077.601,-24819.299]')",
            "0",
        ),
    ] {
        assert_eq!(ok(&mut s, sql), [want], "{sql}");
    }
}
