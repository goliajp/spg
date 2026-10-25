//! 9.2.0 — under MySQL a HAVING without GROUP BY over a query with no
//! aggregate filters the rows, the select list's aliases in scope, as
//! MySQL 9.7.2 does: `select userId + 1 as Next from u having next > 2`.
//! SPG took it for an aggregate query and refused it (1140). An alias of a
//! window is refused as MySQL refuses it (3594).

use crate::e2e_mysqlwire_query::{auth_open_mode, err_of, exec_ok, query_rows, spawn};

#[test]
fn a_mysql_having_without_group_by_filters_rows() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode(&addr);
    exec_ok(&mut s, "create table u (userId int, g int)");
    exec_ok(&mut s, "insert into u values (1, 1), (2, 1), (3, 2)");
    let col = |s: &mut std::net::TcpStream, sql: &str| -> Vec<String> {
        query_rows(s, sql)
            .into_iter()
            .map(|r| r[0].clone().unwrap())
            .collect()
    };
    for (sql, want) in [
        (
            "select userId + 1 as Next from u having next > 2 order by 1",
            &["3", "4"][..],
        ),
        (
            "select userId from u having userId > 1 order by 1",
            &["2", "3"],
        ),
        (
            "select userId as k from u having k > 1 and userId < 3",
            &["2"],
        ),
        ("select userId from u where g = 1 having userId > 1", &["2"]),
        ("select count(*) as c from u having c > 2", &["3"]),
    ] {
        assert_eq!(col(&mut s, sql), want, "{sql}");
    }
    assert_eq!(
        err_of(
            &mut s,
            "select userId, row_number() over (order by userId) as rn from u having rn > 1"
        ),
        (
            3594,
            "HY000".into(),
            "You cannot use the alias 'rn' of an expression containing a window function in \
             this context.'"
                .into()
        )
    );
}
