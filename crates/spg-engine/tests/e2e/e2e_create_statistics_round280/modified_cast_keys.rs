use super::{Engine, err, lines};

#[test]
fn matching_modifiers_keep_column_identity() {
    let mut e = Engine::new();
    for sql in [
        "CREATE TABLE measurements (id int, label varchar(10) COLLATE \"C\", amount numeric(8,2), at_time timestamp(3), zoned timestamp(3) with time zone, units numeric(8))",
        "INSERT INTO measurements VALUES (1,'abcdefghié',12345.676,'2026-12-07 01:02:03.1236','2026-12-07 01:02:03.1236+00',52.8)",
        "CREATE STATISTICS identical ON id, (CAST(label AS character varying(10))::pg_catalog.varchar(10)), (amount::decimal(8,2)), (measurements.at_time::timestamp(3) without time zone), (zoned::timestamptz(3)::timestamp(3) with time zone), (units::numeric(8,0)::numeric(8)) FROM measurements",
    ] {
        e.execute(sql).unwrap_or_else(|err| panic!("{sql}: {err}"));
    }
    assert_eq!(
        lines(
            &mut e,
            "SELECT attname,atttypid,atttypmod FROM pg_attribute WHERE attrelid='measurements'::regclass AND attnum>0 ORDER BY attnum"
        ),
        [
            "id|23|-1",
            "label|1043|14",
            "amount|1700|524294",
            "at_time|1114|3",
            "zoned|1184|3",
            "units|1700|524292",
        ]
    );
    assert_eq!(
        lines(
            &mut e,
            "SELECT label::varchar(10)=label, amount::numeric(8,2)=amount, at_time::timestamp(3)=at_time, zoned::timestamptz(3)=zoned, units::numeric(8,0)=units FROM measurements"
        ),
        ["true|true|true|true|true"]
    );
    assert_eq!(
        lines(
            &mut e,
            "SELECT stxkeys::text,stxkind,stxexprs IS NULL,pg_get_statisticsobjdef(oid) FROM pg_statistic_ext"
        ),
        [
            "1 2 3 4 5 6|{d,f,m}|true|CREATE STATISTICS public.identical ON id, label, amount, at_time, zoned, units FROM measurements"
        ]
    );
    assert_eq!(
        lines(
            &mut e,
            "SELECT refobjsubid,deptype FROM pg_depend WHERE classid='pg_statistic_ext'::regclass AND refclassid='pg_class'::regclass AND objid=(SELECT oid FROM pg_statistic_ext) ORDER BY refobjsubid"
        ),
        ["1|a", "2|a", "3|a", "4|a", "5|a", "6|a"]
    );
    assert_eq!(
        err(
            &mut e,
            "CREATE STATISTICS duplicate ON (label::varchar(10)),label FROM measurements"
        ),
        "duplicate column name in statistics definition"
    );
}

#[test]
fn differing_or_unverified_modifiers_do_not_become_column_keys() {
    let mut e = Engine::new();
    for sql in [
        "CREATE DOMAIN label AS varchar(10)",
        "CREATE TABLE measurements (id int, v varchar(10), raw varchar, n numeric(8,2), ts timestamp(3), raw_ts timestamp, exact_ts timestamp(6), d label)",
    ] {
        e.execute(sql).unwrap_or_else(|err| panic!("{sql}: {err}"));
    }
    for expr in [
        "v::varchar",
        "v::varchar(3)",
        "v::varchar(11)",
        "v::varchar(3)::varchar(10)",
        "v::varchar(10) COLLATE \"C\"",
        "raw::varchar(0)",
        "raw::varchar(256)",
        "n::numeric",
        "n::numeric(9,2)",
        "n::numeric(8,1)",
        "n::numeric(8,2,3)",
        "ts::timestamp",
        "ts::timestamp(2)",
        "ts::timestamp(4)",
        "ts::timestamp(3) with time zone",
        "raw_ts::timestamp(6)",
        "exact_ts::timestamp(7)",
        "d::varchar(10)",
    ] {
        let sql = format!("CREATE STATISTICS refused ON ({expr}),id FROM measurements");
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
