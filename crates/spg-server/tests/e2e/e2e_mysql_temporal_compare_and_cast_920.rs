use crate::e2e_mysqlwire_query::{
    auth_open_mode_with_db, err_of, exec_ok, query_rows, query_scalar, spawn,
};

#[test]
fn mysql_compares_time_with_dates_and_constant_strings() {
    let (_guard, addr) = spawn();
    let mut stream = auth_open_mode_with_db(&addr, "temporal_compare");
    exec_ok(
        &mut stream,
        "create table spans (t time(3), d date, dt datetime(3), s varchar(28), b varbinary(28))",
    );
    exec_ok(
        &mut stream,
        "insert into spans values ('01:02:03', current_date,          concat(current_date,' 01:02:03'),'01:02:03','01:02:03.000')",
    );
    assert_eq!(
        query_rows(
            &mut stream,
            "select s=t, b=t, t=d, t>d, t=dt, t='1:2:3', '10203'=t, t in (s,b) from spans"
        ),
        [[
            Some("0".into()),
            Some("1".into()),
            Some("0".into()),
            Some("1".into()),
            Some("1".into()),
            Some("1".into()),
            Some("1".into()),
            Some("1".into()),
        ]]
    );
    assert_eq!(
        query_scalar(&mut stream, "select count(*) from spans where t='1:2:3'"),
        "1"
    );
}

#[test]
fn mysql_casts_delimited_dates_and_warns_on_invalid_dates() {
    let (_guard, addr) = spawn();
    let mut stream = auth_open_mode_with_db(&addr, "temporal_cast");
    exec_ok(&mut stream, "create table input (id int, c varchar(30))");
    exec_ok(
        &mut stream,
        "insert into input values (1,'junk'),(2,'01:02:03')",
    );
    assert_eq!(
        query_scalar(&mut stream, "select cast('01:02:03' as date)"),
        "2001-02-03"
    );
    assert_eq!(
        query_rows(
            &mut stream,
            "select cast(c as date), cast('7' as datetime) from input order by id"
        ),
        [[None, None], [Some("2001-02-03".into()), None]]
    );
    assert_eq!(
        query_rows(&mut stream, "show warnings"),
        [
            [
                Some("Warning".into()),
                Some("1292".into()),
                Some("Truncated incorrect date value: 'junk'".into())
            ],
            [
                Some("Warning".into()),
                Some("1292".into()),
                Some("Incorrect datetime value: '7'".into())
            ],
            [
                Some("Warning".into()),
                Some("4095".into()),
                Some("Delimiter ':' in position 2 in datetime value '01:02:03' at row 2 is deprecated. Prefer the standard '-'.".into()),
            ],
            [
                Some("Warning".into()),
                Some("1292".into()),
                Some("Incorrect datetime value: '7'".into()),
            ],
        ]
    );
}

#[test]
fn mysql_rejects_invalid_constant_dates_in_comparisons() {
    let (_guard, addr) = spawn();
    let mut stream = auth_open_mode_with_db(&addr, "bad_date_cmp");
    exec_ok(
        &mut stream,
        "create table dates (d date, dt datetime, key (d))",
    );
    exec_ok(
        &mut stream,
        "insert into dates values ('2020-01-02','2020-01-02')",
    );
    assert_eq!(
        err_of(&mut stream, "select count(*) from dates where d = 'junk'"),
        (1525, "HY000".into(), "Incorrect DATE value: 'junk'".into())
    );
    assert_eq!(
        err_of(&mut stream, "select count(*) from dates where 'junk' = dt"),
        (
            1525,
            "HY000".into(),
            "Incorrect DATETIME value: 'junk'".into()
        )
    );
}
