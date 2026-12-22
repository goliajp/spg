//! - rich: views, partitions and inheritance in arms, LATERAL bodies, CTAS,
//!   materialized views, `DO` blocks, functions and triggers
//! - plain: LATERAL bodies with set operations, DISTINCT, LIMIT, subqueries
//! - fns: CTAS over LATERAL set-returning functions

use super::replays_to;

#[test]
fn rich_log_910_left_reads_as_910_replayed_it() {
    replays_to(
        "910-wal-later-arms-rich",
        &[
            (
                r#"SELECT how, x, a FROM z ORDER BY how COLLATE "C", x COLLATE "C", a"#,
                r#"
B1 refused,42P01,NULL
B2 refused,42P01,NULL
B4 refused,42P01,NULL
D1 derived part,a,1
D1 derived part,a,2
D1 derived part,b,1
D1 derived part,b,2
D2 derived inh,a,1
D2 derived inh,b,2
D4 nested,a,1
D4 nested,b,2
G1 sql function,NULL,NULL
L2 inh,a,100
L3 count,a,0
L3 count,b,0
L4 count inh,a,1
L4 count inh,b,1
L5 left,a,NULL
L5 left,b,NULL
T1,a,0
T1,b,0
U1 part arm,k,0
U2 inh arm,i,1
U2 inh arm,k,0
U3 except,a,1
U3 except,b,2
U5 view first,a,1
U5 view first,b,2
U5 view first,b,2
U6 view intersect,a,1
U6 view intersect,b,2
U6 view intersect,b,2
X1 in tx,a,0
X1 in tx,b,0
"#,
            ),
            (
                r#"SELECT * FROM c1 ORDER BY x"#,
                r#"
a,NULL
b,NULL
"#,
            ),
            (
                r#"SELECT table_name, column_name, data_type FROM information_schema.columns WHERE table_name IN ('c1','c2','c3','c4','c5') ORDER BY 1, ordinal_position"#,
                r#"
c1,x,text
c1,a,integer
c2,x,text
c2,n,text
c3,x,text
c3,n,text
c3,k,text
c5,x,text
c5,n,text
"#,
            ),
            (
                r#"SELECT * FROM mv ORDER BY x"#,
                r#"
a,0
b,0
"#,
            ),
            (r#"SELECT * FROM tr"#, ""),
        ],
    );
}

#[test]
fn plain_log_910_left_reads_as_910_replayed_it() {
    replays_to(
        "910-wal-later-arms-plain",
        &[
            (
                r#"SELECT how, x, a FROM z WHERE how NOT LIKE 'P16%' ORDER BY how COLLATE "C", x COLLATE "C", a"#,
                r#"
P1 union,a,10
P1 union,a,11
P1 union,b,20
P10 agg,a,21
P10 agg,b,20
P11 window,a,1
P11 window,a,2
P11 window,b,1
P13 series,a,1
P13 series,b,1
P13 series,b,2
P14 arm subq,a,1
P14 arm subq,a,11
P14 arm subq,b,2
P14 arm subq,b,20
P15 arm exists,a,1
P15 arm exists,b,2
P15 arm exists,r,20
P17 arm group,a,1
P17 arm group,b,2
P17 arm group,r,20
P17 arm group,r,21
P2 union first plain,a,5
P2 union first plain,a,7
P2 union first plain,b,5
P2 union first plain,b,7
P3 distinct on,a,10
P3 distinct on,a,11
P3 distinct on,b,20
P4 distinct,a,1
P4 distinct,b,2
P6 exists,a,10
P6 exists,a,11
P6 exists,b,20
P7 in,a,10
P7 in,a,11
P7 in,b,20
P8 limit,a,11
P8 limit,b,20
P9 limit expr,a,10
P9 limit expr,b,20
"#,
            ),
            (
                r#"SELECT table_name, column_name, data_type FROM information_schema.columns WHERE table_name LIKE 'k_' ORDER BY 1, ordinal_position"#,
                r#"
k1,x,text
k1,k,integer
k2,x,text
k2,j,integer
k3,x,text
k3,j,text
k6,x,text
k6,col0,integer
k7,x,text
k7,m,integer
k8,v,integer
"#,
            ),
            (
                r#"SELECT * FROM k1 ORDER BY 1, 2"#,
                r#"
a,10
a,11
b,20
later,12
"#,
            ),
            (
                r#"SELECT * FROM k2 ORDER BY 1, 2"#,
                r#"
a,2
b,3
"#,
            ),
            (
                r#"SELECT * FROM k3 ORDER BY 1, 2"#,
                r#"
later,abc
"#,
            ),
            (
                r#"SELECT * FROM k4 ORDER BY 1, 2"#,
                r#"
42P01 relation "k4" does not exist
"#,
            ),
            (
                r#"SELECT * FROM k5 ORDER BY 1, 2"#,
                r#"
42P01 relation "k5" does not exist
"#,
            ),
            (
                r#"SELECT * FROM k6 ORDER BY 1, 2"#,
                r#"
a,1
a,1
b,2
"#,
            ),
            (
                r#"SELECT * FROM k7 ORDER BY 1, 2"#,
                r#"
a,10
a,11
b,20
"#,
            ),
            (
                r#"SELECT * FROM k8 ORDER BY 1"#,
                r#"
2
3
"#,
            ),
        ],
    );
}

#[test]
fn fns_log_910_left_reads_as_910_replayed_it() {
    replays_to(
        "910-wal-later-arms-fns",
        &[
            (
                r#"SELECT table_name, column_name, data_type FROM information_schema.columns WHERE table_name IN ('so','sd','sn','sa','sj','sg','su') AND column_name <> 'relname' ORDER BY 1, ordinal_position"#,
                r#"
sa,x,text
sa,v,text
sd,seqstart,bigint
sd,last_value,bigint
sd,is_called,boolean
sg,x,text
sg,i,bigint
sg,o,bigint
sj,x,text
sj,a,integer
sj,b,text
so,option_name,text
so,option_value,text
su,x,text
su,e,text
su,o,bigint
"#,
            ),
            (
                r#"SELECT * FROM sd"#,
                r#"
1,1,f
"#,
            ),
        ],
    );
}
