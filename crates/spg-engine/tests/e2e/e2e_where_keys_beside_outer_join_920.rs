//! 9.2.0 — `FROM a, b, c LEFT JOIN d ON … WHERE a.x = b.y AND …`, the
//! shape psql's `\d` asks for a table's indexes in: with an outer join
//! anywhere in the FROM, no WHERE equality was used as a join key, so the
//! comma-joined relations were crossed in full and filtered after (6.4 s
//! against 44 ms on three tables of 2000 rows, debug build). An equality
//! between relations no outer join can NULL-fill is now a key; one that
//! reads the NULL-filled side stays a filter. The answers are PostgreSQL
//! 18.6's.

use spg_engine::{Engine, QueryResult};

/// Each statement and PostgreSQL 18.6's answer: its rows, columns joined
/// by `|` and rows by `\n`, or its error's SQLSTATE and message.
const CASES: &str = r#"
create table oa (id int primary key, v int)	
create table ob (id int primary key, a int)	
create table oc (id int primary key, b int)	
insert into oa select g, g % 50 from generate_series(1, 300) g	
insert into ob select g, g % 70 from generate_series(1, 300) g	
insert into oc select g, g % 90 from generate_series(1, 200) g	
select count(*) from oa c, oa c2, ob i left join oc con on con.b = i.id where c.id = 7 and c.id = i.a and i.id = c2.id	8
create table pa_ (id int primary key, v int)	
create table pb_ (id int primary key, a int)	
create table pc_ (id int primary key, b int)	
insert into pa_ select g, g % 50 from generate_series(1, 300) g	
insert into pb_ select g, g % 70 from generate_series(1, 300) g	
insert into pc_ select g, g % 90 from generate_series(1, 200) g	
select c.id, c2.id, i.id, con.id from pa_ c, pa_ c2, pb_ i left join pc_ con on con.b = i.id where c.id = i.a and i.id = c2.id and c.id < 10 order by 1, 2, 3, 4	1|1|1|1\n1|1|1|91\n1|1|1|181\n1|71|71|71\n1|71|71|161\n1|141|141|\n1|211|211|\n1|281|281|\n2|2|2|2\n2|2|2|92\n2|2|2|182\n2|72|72|72\n2|72|72|162\n2|142|142|\n2|212|212|\n2|282|282|\n3|3|3|3\n3|3|3|93\n3|3|3|183\n3|73|73|73\n3|73|73|163\n3|143|143|\n3|213|213|\n3|283|283|\n4|4|4|4\n4|4|4|94\n4|4|4|184\n4|74|74|74\n4|74|74|164\n4|144|144|\n4|214|214|\n4|284|284|\n5|5|5|5\n5|5|5|95\n5|5|5|185\n5|75|75|75\n5|75|75|165\n5|145|145|\n5|215|215|\n5|285|285|\n6|6|6|6\n6|6|6|96\n6|6|6|186\n6|76|76|76\n6|76|76|166\n6|146|146|\n6|216|216|\n6|286|286|\n7|7|7|7\n7|7|7|97\n7|7|7|187\n7|77|77|77\n7|77|77|167\n7|147|147|\n7|217|217|\n7|287|287|\n8|8|8|8\n8|8|8|98\n8|8|8|188\n8|78|78|78\n8|78|78|168\n8|148|148|\n8|218|218|\n8|288|288|\n9|9|9|9\n9|9|9|99\n9|9|9|189\n9|79|79|79\n9|79|79|169\n9|149|149|\n9|219|219|\n9|289|289|
create table qa (id int primary key, v int)	
create table qb (id int primary key, a int)	
create table qc (id int primary key, b int)	
insert into qa select g, g from generate_series(1, 50) g	
insert into qb select g, g + 3 from generate_series(1, 50) g	
insert into qc select g, g from generate_series(1, 20) g	
select count(*), count(con.id) from qa c, qb i left join qc con on con.b = i.id where c.id = i.a and con.id is null	27|0
create table ra (id int primary key)	
create table rb (id int primary key, a int)	
create table rc (id int primary key, b int)	
insert into ra select g from generate_series(1, 30) g	
insert into rb select g, g from generate_series(5, 40) g	
insert into rc select g, g from generate_series(1, 20) g	
select count(*) from ra c, rb i right join rc con on con.b = i.id where c.id = i.a	16
create table sa (id int primary key)	
create table sb (id int primary key, a int)	
create table sc (id int primary key, b int)	
insert into sa select g from generate_series(1, 30) g	
insert into sb select g, g from generate_series(5, 40) g	
insert into sc select g, g from generate_series(1, 20) g	
select count(*) from sa c, sb i full join sc con on con.b = i.id where c.id = i.a	26
create table ta (id int primary key)	
create table tb (id int primary key, a int)	
create table tc (id int primary key, b int)	
insert into ta select g from generate_series(1, 30) g	
insert into tb select g, g from generate_series(5, 40) g	
insert into tc select g, g from generate_series(1, 20) g	
select count(*) from ta c, tb i left join tc con on con.b = i.id where c.id = con.id	16
create table ua (uid int primary key)	
create table ub (id int primary key, a int)	
create table uc (id int primary key, b int)	
insert into ua select g from generate_series(1, 30) g	
insert into ub select g, g from generate_series(5, 40) g	
insert into uc select g, g from generate_series(1, 20) g	
select count(*) from ua c, ub i left join uc con on con.b = i.id where uid = a	26
create table la (id int primary key)	
create table lb (id int primary key, x int)	
create table lc (id int primary key, y int)	
insert into la select g from generate_series(1, 10) g	
insert into lb select g, g from generate_series(1, 5) g	
insert into lc select g, case when g % 3 = 0 then null else g end from generate_series(1, 10) g	
select count(*) from la a left join lb b on b.id = a.id, lc c where b.x = c.y	4
create table va (uid int primary key)	
create table vb (id int primary key, ua int)	
create table vc (id int primary key, b int)	
insert into va select g from generate_series(1, 30) g	
insert into vb select g, g from generate_series(5, 40) g	
insert into vc select g, g from generate_series(1, 20) g	
select count(*) from va c, vb i right join vc con on con.b = i.id where uid = ua	16
"#;

fn answer(e: &mut Engine, sql: &str) -> String {
    match e.execute(sql) {
        Ok(QueryResult::Rows { rows, .. }) => (rows.iter())
            .map(|r| {
                (r.values.iter())
                    .map(|v| match v {
                        spg_storage::Value::Null => String::new(),
                        spg_storage::Value::Bool(b) => String::from(if *b { "t" } else { "f" }),
                        // a value of several lines, as rows are
                        v => spg_engine::eval::value_to_text(v).replace('\n', "\\n"),
                    })
                    .collect::<Vec<_>>()
                    .join("|")
            })
            .collect::<Vec<_>>()
            .join("\\n"),
        Ok(_) => String::new(),
        Err(err) => {
            let (code, msg) = spg_engine::sqlstate::error_to_wire(&err);
            let (primary, detail, _) = spg_engine::sqlstate::split_detail_and_hint(&msg);
            let primary = spg_engine::sqlstate::without_table_suffix(&code, primary);
            let detail = detail.and_then(|d| d.lines().next());
            let detail = detail.map_or(String::new(), |d| format!("\\nDETAIL: {d}"));
            format!("ERROR: {code}: {primary}{detail}")
        }
    }
}

#[test]
fn outer_join_queries_answer_as_postgresql_does() {
    let mut e = Engine::new();
    let mut wrong = Vec::new();
    for line in CASES.lines().filter(|l| !l.is_empty()) {
        let (sql, want) = line.split_once('\t').unwrap();
        let got = answer(&mut e, sql);
        if got != want {
            wrong.push(format!("{sql}\n  want {want}\n  got  {got}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// The comma-joined spelling costs about what the JOIN … ON one does: it
/// cost forty times as much when it crossed the relations in full.
#[test]
fn a_where_equality_beside_an_outer_join_is_a_join_key() {
    let mut e = Engine::new();
    for sql in [
        "create table ka (id int primary key, v int)",
        "create table kb (id int primary key, a int)",
        "create table kc (id int primary key, b int)",
        "insert into ka select g, g from generate_series(1, 1000) g",
        "insert into kb select g, g from generate_series(1, 1000) g",
        "insert into kc select g, g from generate_series(1, 1000) g",
    ] {
        e.execute(sql).unwrap();
    }
    let fastest = |e: &mut Engine, sql: &str| {
        (0..3)
            .map(|_| {
                let t = std::time::Instant::now();
                assert_eq!(answer(e, sql), "1", "{sql}");
                t.elapsed()
            })
            .min()
            .unwrap()
    };
    let commas = fastest(
        &mut e,
        "select count(*) from ka c, ka c2, kb i left join kc con on con.b = i.id \
         where c.id = 7 and c.id = i.a and i.id = c2.id",
    );
    let joins = fastest(
        &mut e,
        "select count(*) from ka c join kb i on c.id = i.a join ka c2 on i.id = c2.id \
         left join kc con on con.b = i.id where c.id = 7",
    );
    assert!(commas < joins * 8, "{commas:?} against {joins:?}");
}
