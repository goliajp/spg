//! 9.2.0 — pgvector's functions and distance operators, as PostgreSQL
//! 18.6 with pgvector 0.8.7 answers them. SPG had none of the functions
//! (`function vector_dims(USER-DEFINED) does not exist`, 9.1.0 alike), no
//! `<+>`, `<~>` or `<%>`, no cast between a vector and an array, and summed
//! its distances in double precision where pgvector sums in single, so the
//! digits differed and `[3e38] <-> [-3e38]` was finite.

use crate::common;
use crate::e2e_drop_column_920::start;
use crate::e2e_error_position_900::{field, query};
use crate::e2e_table_locks_920::{err_detail, ok, unique_dir};
use crate::e2e_zone_name_position_920::error;

#[test]
fn pgvector_functions_answer_as_pgvector_does() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = common::ChildGuard(child);
    // without the extension there is no such function
    assert_eq!(
        err_detail(&mut s, "select vector_dims('[1]')").0,
        "42883 function vector_dims(unknown) does not exist"
    );
    ok(&mut s, "create extension if not exists vector");
    for (sql, want) in [
        (
            "select vector_dims('[1,2,3]'::vector), vector_dims('[1,2]'::halfvec), \
             vector_norm('[3,4]'::vector), l2_norm('[3,4]'::halfvec)",
            "3|2|5|5",
        ),
        (
            "select l2_distance('[1,2]'::vector, '[4,6]'), inner_product('[1,2]'::vector, '[3,4]'), \
             cosine_distance('[1,2]'::vector, '[2,4]'), l1_distance('[1,2]'::vector, '[4,6]')",
            "5|11|0|7",
        ),
        (
            "select '[1,2]'::vector <-> '[4,6]', '[1,2]'::vector <#> '[3,4]', \
             '[1,0]'::vector <=> '[0,1]', '[1,2]'::vector <+> '[4,6]'",
            "5|-11|1|7",
        ),
        (
            "select l2_distance('[1,2]'::halfvec, '[4,6]'::halfvec), \
             '[1,2]'::halfvec <#> '[3,4]'::halfvec, '[1,2]'::halfvec <=> '[2,4]'::halfvec, \
             '[1,2]'::halfvec <+> '[4,6]'",
            "5|-11|0|7",
        ),
        (
            "select cosine_distance('[1,0]'::vector, '[0,0]'), \
             cosine_distance('[1,0]'::vector, '[-1,0]'), cosine_distance('[1,2]'::vector, '[-1,-2]')",
            "NaN|2|2",
        ),
        // pgvector sums in single precision, in the lanes its build adds in
        (
            "select '[0.1,0.2]'::vector <-> '[0.3,0.5]'::vector, \
             '[0.1,0.2]'::vector <#> '[0.3,0.5]'::vector, '[0.1,0.2]'::vector <=> '[0.3,0.5]'::vector",
            "0.36055514159804963|-0.12999999523162842|0.0029455637425352954",
        ),
        (
            "select '[0.1,0.2]'::halfvec <-> '[0.3,0.5]'::halfvec, \
             '[0.1,0.2]'::halfvec <#> '[0.3,0.5]'::halfvec, \
             '[0.1,0.2]'::halfvec <=> '[0.3,0.5]'::halfvec",
            "0.3606363840471505|-0.1299731433391571|0.0029510241052558284",
        ),
        // a fused multiply-add rounds once: the sum lies just below the
        // midpoint between two reals, which rounding it twice would cross
        (
            "select inner_product('[1.0000001,5.960465e-08]'::vector, '[1,0.9999999]'), \
             '[1.0000001,5.960465e-08]'::vector <#> '[1,0.9999999]'",
            "1.0000001192092896|-1.0000001192092896",
        ),
        (
            "select '[3e38]'::vector <-> '[-3e38]'::vector, '[3e38]'::vector <#> '[3e38]'::vector, \
             '[3e38,0]'::vector <=> '[3e38,0]'::vector, vector_norm('[3e38,3e38]')",
            "Infinity|-Infinity|NaN|4.2426406948942856e+38",
        ),
        (
            "select '[0.1,0.2,0.3]'::vector <+> '[0.3,0.5,0.7]', \
             l1_distance('[0.1,0.2]'::halfvec, '[0.3,0.5]'::halfvec), \
             vector_l2_squared_distance('[0.1,0.2]', '[0.3,0.5]'), \
             vector_negative_inner_product('[0.1,0.2]', '[0.3,0.5]')",
            "0.8999999761581421|0.5001220703125|0.1300000101327896|-0.12999999523162842",
        ),
        (
            "select vector_norm('[0.1,0.2,0.3]'), l2_norm('[0.1,0.2,0.3]'::halfvec), \
             l2_normalize('[0.1,0.2,0.3]'::vector), l2_normalize('[0.1,0.2,0.3]'::halfvec)",
            "0.37416575022665244|0.3741722707215462|[0.26726124,0.5345225,0.80178374]|\
             [0.26708984,0.5341797,0.8017578]",
        ),
        (
            "select l2_normalize('[3,4]'::vector), l2_normalize('[3,4]'::halfvec), \
             l2_normalize('[0,0]'::vector), l2_normalize('[1e-40,0]'::vector)",
            "[0.6,0.8]|[0.60009766,0.7998047]|[0,0]|[1,0]",
        ),
        (
            "select cosine_distance('[0.1,0.2,0.3]'::vector, '[0.3,0.2,0.1]'), \
             cosine_distance('[1,1]'::vector, '[1,1.0000001]'), \
             inner_product('[0.1,0.2,0.3]'::vector, '[0.3,0.2,0.1]'), \
             l2_distance('[0.1,0.2,0.3]'::vector, '[0.3,0.2,0.1]')",
            "0.285714316124816|5.960463944632011e-08|0.10000000149011612|0.28284273565538476",
        ),
        (
            "select vector_spherical_distance('[0.6,0.8]', '[0.8,0.6]'), \
             vector_spherical_distance('[1,0]', '[-1,0]'), \
             halfvec_spherical_distance('[0.6,0.8]', '[0.8,0.6]')",
            "0.09033442723544252|1|0.09042328562941536",
        ),
        (
            "select subvector('[1,2,3,4,5]'::vector, 2, 3), subvector('[1,2,3,4,5]'::halfvec, 2, 3), \
             subvector('[1,2,3]'::vector, 0, 2), subvector('[1,2,3]'::vector, 3, 5), \
             subvector('[1,2,3]'::vector, -5, 7), subvector('[1,2]'::vector, 1, 2147483647)",
            "[2,3,4]|[2,3,4]|[1]|[3]|[1]|[1,2]",
        ),
        (
            "select binary_quantize('[1,-2,0,3]'::vector), binary_quantize('[1,-2,0,3]'::halfvec), \
             pg_typeof(binary_quantize('[1]'::vector)), binary_quantize('[0,-0.0,1e-30]'::vector)",
            "1001|1001|bit|001",
        ),
        (
            "select hamming_distance('101'::bit(3), '011'::bit(3)), '101'::bit(3) <~> '011', \
             hamming_distance('101', '011'), jaccard_distance('1100'::bit(4), '1010'::bit(4)), \
             B'1100' <%> '1010', jaccard_distance('0000'::bit(4), '0000'::bit(4))",
            "2|2|2|0.6666666666666667|0.6666666666666667|1",
        ),
        (
            "select vector_add('[1,2]', '[3,4]'), vector_sub('[1,2]', '[3,4]'), \
             vector_mul('[1,2]', '[3,4]'), vector_concat('[1]', '[2]'), halfvec_add('[1,2]', '[3,4]'), \
             halfvec_mul('[1.5,2]', '[2,2]'), halfvec_concat('[1]', '[2]')",
            "[4,6]|[-2,-2]|[3,8]|[1,2]|[4,6]|[3,4]|[1,2]",
        ),
        (
            "select vector_avg('{2,4,6}'), vector_avg('{0,4,6}'), halfvec_avg('{2,4,6}'), \
             vector_avg(array[2,4,6,8])",
            "[2,3]|NULL|[2,3]|[2,3,4]",
        ),
        (
            "select vector_avg(array[2,4,6]::real[]), vector_avg(array[2,4,6]::numeric[]), \
             vector_avg(array[2,4,6]::bigint[]), vector_avg(array[2,4,6]::smallint[]), \
             array_to_vector(array[1.5,2]::numeric[], -1, true), \
             array_to_halfvec(array[1.5,2]::real[], 2, true)",
            "[2,3]|[2,3]|[2,3]|[2,3]|[1.5,2]|[1.5,2]",
        ),
        (
            "select vector('[1,2]', 2, true), halfvec('[1,2]', 2, true), \
             vector_to_halfvec('[1,2]', -1, true), halfvec_to_vector('[1,2]', -1, true), \
             vector_to_float4('[1,2]', -1, true), halfvec_to_float4('[1,2]', 2, true)",
            "[1,2]|[1,2]|[1,2]|[1,2]|{1,2}|{1,2}",
        ),
        (
            "select vector_dims(null::halfvec), subvector(null::vector, 1, 1), \
             subvector('[1]'::vector, null, 1), l2_distance(null, '[1]'::vector)",
            "NULL|NULL|NULL|NULL",
        ),
        // a vector beside a halfvec is read as one
        (
            "select l2_distance('[1,2]'::vector, '[1,2]'::halfvec(2)), \
             inner_product('[1,2]'::halfvec, '[1,2]'::vector), \
             cosine_distance('[1,2]'::halfvec, '[1,2]'), '[1,2]'::vector <-> '[1,2]'::halfvec",
            "0|5|0|0",
        ),
    ] {
        assert_eq!(ok(&mut s, sql), [want], "{sql}");
    }
}

#[test]
fn a_vector_is_cast_to_and_from_an_array() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = common::ChildGuard(child);
    for sql in [
        "create extension if not exists vector",
        "create table av (id int, v vector(2))",
        "insert into av values (1, array[1,2])",
        "insert into av values (2, array[1.5,2]::real[])",
    ] {
        ok(&mut s, sql);
    }
    for (sql, want) in [
        (
            "select id, v, v::real[], pg_typeof(v::real[]) from av order by id",
            &["1|[1,2]|{1,2}|real[]", "2|[1.5,2]|{1.5,2}|real[]"][..],
        ),
        (
            "select array_to_vector(array[1,2,3], 3, true), array[1,2]::vector, \
             array[1.5,2]::vector, array[1,2]::real[]::vector, array[1,2]::float8[]::halfvec, \
             array[1,2]::numeric[]::halfvec(2)",
            &["[1,2,3]|[1,2]|[1.5,2]|[1,2]|[1,2]|[1,2]"],
        ),
        (
            "select '[1,2]'::vector::real[], '[1,2]'::halfvec::real[], \
             array[16777217]::vector, array[0.1]::numeric[]::vector",
            &["{1,2}|{1,2}|[1.6777216e+07]|[0.1]"],
        ),
        (
            "select v <-> '[0,0]', v <#> '[1,1]', v <=> '[1,1]', v <+> '[1,1]', \
             inner_product(v, v), l2_normalize(v), subvector(v, 2, 1), binary_quantize(v), \
             vector_dims(v) from av where id = 1",
            &["2.23606797749979|-3|0.05131670194948623|1|5|[0.4472136,0.8944272]|[2]|11|2"],
        ),
    ] {
        assert_eq!(ok(&mut s, sql), want, "{sql}");
    }
    for (sql, want) in [
        (
            "insert into av values (3, array[1,2,3])",
            "22000 expected 2 dimensions, not 3",
        ),
        (
            "select array[1,null]::vector",
            "22004 array must not contain nulls",
        ),
        (
            "select array[]::int[]::halfvec",
            "22000 halfvec must have at least 1 dimension",
        ),
        (
            "select array[[1,2],[3,4]]::vector",
            "22000 array must be 1-D",
        ),
        (
            "select array[1,2]::vector(3)",
            "22000 expected 3 dimensions, not 2",
        ),
        (
            "select array['nan']::float8[]::vector",
            "22000 NaN not allowed in vector",
        ),
        (
            "select array[1e39]::float8[]::halfvec",
            "22000 infinite value not allowed in halfvec",
        ),
        (
            "select array[70000]::halfvec",
            "22003 \"70000\" is out of range for type halfvec",
        ),
        (
            "select array_fill(1, array[16001])::vector",
            "54000 vector cannot have more than 16000 dimensions",
        ),
        (
            "select array['1e-50']::numeric[]::vector",
            "22003 \"0.00000000000000000000000000000000000000000000000001\" is out of range \
             for type real",
        ),
        (
            "select array[1,2]::bigint[]::vector",
            "42846 cannot cast type bigint[] to vector",
        ),
    ] {
        assert_eq!(err_detail(&mut s, sql).0, want, "{sql}");
    }
}

#[test]
fn a_call_or_operand_pgvector_refuses_is_refused_alike() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = common::ChildGuard(child);
    ok(&mut s, "create extension if not exists vector");
    for (sql, want) in [
        (
            "select l2_distance('[1,2]'::vector, '[1,2,3]'::vector)",
            "22000 different vector dimensions 2 and 3",
        ),
        (
            "select '[1,2]'::vector <-> '[1,2,3]'",
            "22000 different vector dimensions 2 and 3",
        ),
        (
            "select '[1,2]'::vector <+> '[3,5,6]'",
            "22000 different vector dimensions 2 and 3",
        ),
        (
            "select '101'::bit(3) <~> '01'::bit(2)",
            "22000 different bit lengths 3 and 2",
        ),
        (
            "select jaccard_distance('101'::bit(3), '01'::bit(2))",
            "22000 different bit lengths 3 and 2",
        ),
        (
            "select subvector('[1,2,3]'::vector, 4, 1)",
            "22000 vector must have at least 1 dimension",
        ),
        (
            "select subvector('[1,2,3]'::halfvec, 1, 0)",
            "22000 halfvec must have at least 1 dimension",
        ),
        (
            "select vector_avg('{2}')",
            "22000 vector must have at least 1 dimension",
        ),
        (
            "select vector_avg('{}')",
            "XX000 vector_avg: expected state array",
        ),
        (
            "select subvector('[1,2,3]'::vector, 2, -1)",
            "22000 vector must have at least 1 dimension",
        ),
        (
            "select vector('[1,2]', 3, true)",
            "22000 expected 3 dimensions, not 2",
        ),
        (
            "select '[70000]'::vector <-> '[1]'::halfvec",
            "22003 \"70000\" is out of range for type halfvec",
        ),
        (
            "select vector_to_halfvec('[70000]', -1, true)",
            "22003 \"70000\" is out of range for type halfvec",
        ),
        (
            "select vector_dims(NULL)",
            "42725 function vector_dims(unknown) is not unique",
        ),
        (
            "select l2_distance('[1,2]', '[3,4]')",
            "42725 function l2_distance(unknown, unknown) is not unique",
        ),
        (
            "select l2_norm('[1,2]'::vector)",
            "42725 function l2_norm(vector) is not unique",
        ),
        (
            "select l2_norm(null::vector)",
            "42725 function l2_norm(vector) is not unique",
        ),
        (
            "select l2_normalize('[1,2]')",
            "42725 function l2_normalize(unknown) is not unique",
        ),
        (
            "select subvector('[1,2]', 1, 1)",
            "42725 function subvector(unknown, integer, integer) is not unique",
        ),
        (
            "select array_to_vector(array[1,2]::bigint[], -1, true)",
            "42725 function array_to_vector(bigint[], integer, boolean) is not unique",
        ),
        (
            "select array_to_vector(array[1,2]::smallint[], -1, true)",
            "42725 function array_to_vector(smallint[], integer, boolean) is not unique",
        ),
        (
            "select vector_norm('[1,2]'::halfvec)",
            "42883 function vector_norm(halfvec) does not exist",
        ),
        (
            "select vector_norm(null::halfvec)",
            "42883 function vector_norm(halfvec) does not exist",
        ),
        (
            "select vector_dims('[1,2]'::text)",
            "42883 function vector_dims(text) does not exist",
        ),
        (
            "select l2_distance('[1,2]'::vector, 5)",
            "42883 function l2_distance(vector, integer) does not exist",
        ),
        (
            "select subvector('[1,2,3]'::vector, 1.5, 1)",
            "42883 function subvector(vector, numeric, integer) does not exist",
        ),
    ] {
        assert_eq!(err_detail(&mut s, sql).0, want, "{sql}");
    }
    // a typed operand of no vector type, with PostgreSQL's hint
    ok(&mut s, "create table vt (v vector(2), t text)");
    ok(&mut s, "insert into vt values ('[1,2]', '[0,0]')");
    let msgs = query(&mut s, "select v <-> t from vt");
    let e = msgs.iter().find(|m| m.ty == b'E').expect("an error");
    assert_eq!(
        field(&e.body, b'M').as_deref(),
        Some("operator does not exist: vector <-> text")
    );
    assert_eq!(
        field(&e.body, b'H').as_deref(),
        Some(
            "No operator matches the given name and argument types. You might need to add explicit type casts."
        )
    );
    // converted, not read: no literal is where it failed
    assert_eq!(
        error(&mut s, "select vector_to_halfvec('[70000]', -1, true)").1,
        None
    );
    assert_eq!(error(&mut s, "select vector_dims(NULL)").1, Some(8));
}

#[test]
fn pgvector_results_reach_clients_typed() {
    use crate::e2e_pg_extended::{local_spawn, open, unique_tmpdir};
    use crate::e2e_user_type_wire_920::{simple, text};
    let dir = unique_tmpdir();
    let (raw, addrs) = local_spawn(&dir.join("spg.db"));
    let _guard = common::ChildGuard(raw);
    let mut s = open(addrs.pgwire.as_ref().unwrap());
    simple(&mut s, "create extension vector");
    simple(&mut s, "create table vw (v vector(2))");
    simple(&mut s, "insert into vw values ('[3,4]')");
    let (_, rows) = simple(
        &mut s,
        "select 'vector'::regtype::oid, 'halfvec'::regtype::oid",
    );
    let vector: u32 = text(&rows[0][0]).parse().unwrap();
    let halfvec: u32 = text(&rows[0][1]).parse().unwrap();
    let sql = "select vector_dims(v), l2_distance(v, v), l2_normalize(v), \
               l2_normalize(v::halfvec), binary_quantize(v), v::real[], v <+> v, v <-> '[0,0]' \
               from vw";
    let (oids, rows) = simple(&mut s, sql);
    assert_eq!(oids, [23, 701, vector, halfvec, 1560, 1021, 701, 701]);
    assert_eq!(text(&rows[0][7]), "5");
}
