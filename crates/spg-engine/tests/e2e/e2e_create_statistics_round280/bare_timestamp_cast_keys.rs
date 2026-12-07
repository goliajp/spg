use super::{Engine, err, lines};

#[test]
fn bare_timestamp_casts_keep_their_column_keys() {
    let mut e = Engine::new();
    for sql in [
        "CREATE DOMAIN plain_time AS timestamp",
        "CREATE TABLE readings (id int, ts timestamp, tz timestamptz, ts3 timestamp(3), tz6 timestamptz(6), d plain_time)",
        "CREATE STATISTICS readings_time ON id, (readings.ts::pg_catalog.timestamp), (CAST(tz AS timestamp with time zone)::timestamptz) FROM readings",
    ] {
        e.execute(sql).unwrap_or_else(|err| panic!("{sql}: {err}"));
    }
    assert_eq!(
        lines(
            &mut e,
            "SELECT attname,atttypid,atttypmod FROM pg_attribute WHERE attrelid='readings'::regclass AND attnum BETWEEN 1 AND 5 ORDER BY attnum"
        ),
        [
            "id|23|-1",
            "ts|1114|-1",
            "tz|1184|-1",
            "ts3|1114|3",
            "tz6|1184|6"
        ]
    );
    assert_eq!(
        lines(
            &mut e,
            "SELECT stxkeys::text,stxkind,stxexprs IS NULL,pg_get_statisticsobjdef(oid) FROM pg_statistic_ext"
        ),
        ["1 2 3|{d,f,m}|true|CREATE STATISTICS public.readings_time ON id, ts, tz FROM readings"]
    );
    assert_eq!(
        lines(
            &mut e,
            "SELECT refobjsubid,deptype FROM pg_depend WHERE classid='pg_statistic_ext'::regclass AND refclassid='pg_class'::regclass AND objid=(SELECT oid FROM pg_statistic_ext) ORDER BY refobjsubid"
        ),
        ["1|a", "2|a", "3|a"]
    );
    assert_eq!(
        err(
            &mut e,
            "CREATE STATISTICS dupe ON (ts::timestamp),ts FROM readings"
        ),
        "duplicate column name in statistics definition"
    );
}

#[test]
fn timestamp_casts_with_different_type_identity_remain_expressions() {
    let mut e = Engine::new();
    for sql in [
        "CREATE DOMAIN plain_time AS timestamp",
        "CREATE TABLE readings (id int, ts timestamp, tz timestamptz, ts3 timestamp(3), tz6 timestamptz(6), d plain_time)",
    ] {
        e.execute(sql).unwrap_or_else(|err| panic!("{sql}: {err}"));
    }
    for expr in [
        "ts::timestamp(6)",
        "tz::timestamptz(6)",
        "ts3::timestamp",
        "tz6::timestamptz",
        "ts::timestamptz",
        "d::timestamp",
    ] {
        let sql = format!("CREATE STATISTICS refused ON ({expr}),id FROM readings");
        assert!(
            err(&mut e, &sql).contains("supports only plain column keys"),
            "{sql}"
        );
    }
    assert_eq!(
        lines(&mut e, "SELECT count(*) FROM pg_statistic_ext"),
        ["0"]
    );
}
