//! 9.2.0 — `varchar[]` and `char(n)[]` columns take values, and the
//! native protocol sends every type as its text output.
//!
//! An insert into a `varchar(5)[]` column was refused (`expected
//! VARCHAR[], got TEXT`), whether the value was written `'{ab,cd}'` or
//! `ARRAY['ab','cd']`; a varchar array rendered as text was its debug form;
//! and the native protocol sent a `time` as `Time(36672000000)`. Expected
//! values are PostgreSQL 18.6's.

use std::time::Duration;

use spg_wire::WireValue;

use crate::common::{ChildGuard, ServerBuilder, connect_to};
use crate::e2e_half::{expect_cc, run_select, send_query};

fn texts(rows: Vec<Vec<WireValue>>) -> Vec<Vec<String>> {
    rows.into_iter()
        .map(|r| {
            r.into_iter()
                .map(|v| match v {
                    WireValue::Text(t) => t,
                    WireValue::BigInt(n) => n.to_string(),
                    other => format!("{other:?}"),
                })
                .collect()
        })
        .collect()
}

#[test]
fn varchar_arrays_store_and_every_type_reaches_the_wire_as_text() {
    let (raw, addrs) = ServerBuilder::new().spawn();
    let _child = ChildGuard(raw);
    let mut s = connect_to(&addrs.native);
    s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    assert_eq!(
        texts(run_select(
            &mut s,
            "SELECT '10:11:12'::time, '10:00+02'::timetz, ARRAY['ab','cd']::varchar[], \
             '{ab,cd}'::varchar[]::text"
        )),
        [["10:11:12", "10:00:00+02", "{ab,cd}", "{ab,cd}"]]
    );
    for sql in [
        "CREATE TABLE va (v varchar(5)[], c char(2)[])",
        "INSERT INTO va VALUES ('{ab,cd}', '{x,yz}')",
        "INSERT INTO va VALUES (ARRAY['ab','cd'], ARRAY['x','yz'])",
    ] {
        send_query(&mut s, sql);
        expect_cc(&mut s);
    }
    assert_eq!(
        texts(run_select(&mut s, "SELECT count(*), min(v::text) FROM va")),
        [["2", "{ab,cd}"]]
    );
}
