//! Nested LATERAL, VALUES, table functions, ROLLUP and PREPARE.

use super::replays_to;

#[test]
fn more_log_910_left_reads_as_910_replayed_it() {
    replays_to(
        "910-wal-later-arms-more",
        &[
            (
                r#"SELECT how, x, a FROM z ORDER BY how COLLATE "C", x COLLATE "C", a COLLATE "C""#,
                r#"
M01 nested,a,10
M01 nested,a,11
M01 nested,b,20
M02 nested union,a,10
M02 nested union,a,11
M02 nested union,a,99
M02 nested union,b,20
M03 values,a,1
M03 values,b,2
M04 values plain,a,1
M04 values plain,a,2
M04 values plain,b,1
M04 values plain,b,2
M10 cte arms,NULL,1
M10 cte arms,NULL,10
M10 cte arms,NULL,11
M10 cte arms,NULL,2
M10 cte arms,NULL,20
M11 recursive,NULL,1
M11 recursive,NULL,2
M11 recursive,NULL,3
M12 table fn,a,v1
M12 table fn,b,v2
M13 json,a,1
M13 json,a,2
M13 json,a,3
M14 unnest,a,1
M14 unnest,a,5
M14 unnest,b,2
M14 unnest,b,5
M15 group,a,2
M15 group,b,2
M16 rollup,a,21
M16 rollup,b,20
M16 rollup,b,21
M17 arm rollup,1,21
M17 arm rollup,2,20
M17 arm rollup,k,h
M17 arm rollup,NULL,41
M18 arm join,a,11
M18 arm join,b,20
M18 arm join,k,h
M19 arm lateral,a,10
M19 arm lateral,a,11
M19 arm lateral,b,20
M19 arm lateral,k,h
M20 arm srf,g,1
M20 arm srf,g,2
M20 arm srf,g,3
M20 arm srf,k,h
M21 arm window,1,1
M21 arm window,1,2
M21 arm window,2,3
M21 arm window,k,h
M22 arm limit,2,20
M22 arm limit,k,h
M23 ties,a,1
M23 ties,a,1
M23 ties,b,2
M24 union,a,upd
M24 union,b,upd
M25 tableoid,1,p1
M25 tableoid,2,p1
M25 tableoid,k,h
M26 ctid,a,(0,1)
M26 ctid,a,(0,2)
M26 ctid,b,(0,3)
M27 left null,a,NULL
M27 left null,b,20
M28 row,a,(1,10,"[1,2]")
M28 row,a,(1,11,[3])
M28 row,b,(2,20,[])
M30 scalar corr,a,1
M30 scalar corr,b,1
M31 scalar union,a,3
M31 scalar union,b,3
M33 prepared,k,h
"#,
            ),
            (
                r#"SELECT table_name, column_name, data_type FROM information_schema.columns WHERE table_name IN ('n1','n2','n3','n4','n5') ORDER BY 1, ordinal_position"#,
                r#"
n1,v,numeric
n2,x,text
n2,v,text
n3,x,text
n3,k,text
n3,b,text
n4,x,text
n4,u,integer
n5,x,text
n5,k,integer
"#,
            ),
            (
                r#"SELECT * FROM mv ORDER BY 1"#,
                r#"
0
"#,
            ),
            (
                r#"SELECT * FROM n1"#,
                r#"
NULL
13.6666666666666667
"#,
            ),
            (
                r#"SELECT * FROM n2 ORDER BY 1"#,
                r#"
a,v1
b,v2
"#,
            ),
            (
                r#"SELECT * FROM n3 ORDER BY 1"#,
                r#"
a,NULL,NULL
b,NULL,NULL
"#,
            ),
            (
                r#"SELECT * FROM n4 ORDER BY 1, 2"#,
                r#"
a,1
a,5
b,2
b,5
"#,
            ),
            (
                r#"SELECT * FROM n5 ORDER BY 1, 2"#,
                r#"
a,1
b,2
"#,
            ),
        ],
    );
}
