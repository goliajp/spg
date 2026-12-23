use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use super::*;

/// `(respelled, calls of the built-in, calls in FROM)`.
fn text(r: Respelled) -> (String, usize, usize) {
    match r {
        Respelled::Text {
            text,
            expr_calls,
            from_calls,
        } => (text, expr_calls, from_calls),
        other => panic!("{other:?}"),
    }
}

fn holds(kind: Kind, original: &str, candidate: &str) -> bool {
    let (mut tree, _) = read(kind, original, true).unwrap();
    forget_source(&mut tree);
    reads_as(kind, candidate, &tree)
}

/// `stmts` in a body, one per line.
fn body(stmts: &str) -> String {
    format!("declare n int; r record; a int[];\nbegin\n{stmts}\nend")
}

#[test]
fn the_comma_form_becomes_the_in_form_in_every_spelling() {
    for (from, to) in [
        ("position('l', s)", "POSITION(('l') IN ( s))"),
        ("\"position\"('l',s)", "POSITION(('l') IN (s))"),
        (
            "pg_catalog . \"position\" /* c */ ('l' , s )",
            "POSITION   /* c */ (('l' ) IN ( s ))",
        ),
        (
            "1 + Position('a', 'b' || position('c', s))",
            "1 + POSITION(('a') IN ( 'b' || POSITION(('c') IN ( s))))",
        ),
        ("position(all 'l', s)", "POSITION(all( 'l') IN ( s))"),
    ] {
        let calls = from.to_lowercase().matches("position").count();
        assert_eq!(text(expression(from)), (String::from(to), calls, 0));
    }
}

#[test]
fn what_holds_no_such_call_stays_as_it_is() {
    for same in [
        "POSITION('l' IN s)",
        "strpos(s, 'l')",
        "'position(a, b)' || s",
        "u.position('l', s)",
        "\"position\"('l', s) over ()",
        "\"position\"('l', s, 1)",
        "position",
    ] {
        assert_eq!(expression(same), Respelled::Unchanged, "{same}");
    }
    assert_eq!(expression("position('l', a) over"), Respelled::Unparsed);
    assert_eq!(expression("position('l', a"), Respelled::Unparsed);
}

#[test]
fn a_call_in_from_keeps_its_order_under_a_quoted_name() {
    let from = "select * from position(7, 3) x, pg_catalog.position(7, 3) y, \
                rows from (position(7, 3), \"position\"(1, position('a', s))) z";
    let to = "select * from \"position\"(7, 3) x, pg_catalog.position(7, 3) y, \
              rows from (\"position\"(7, 3), \"position\"(1, POSITION(('a') IN ( s)))) z";
    assert_eq!(text(statement(from)), (String::from(to), 1, 4));
}

/// Beside a plain call, one with a clause after its `)` keeps its reading.
#[test]
fn a_call_with_a_clause_after_it_gets_only_its_name_quoted() {
    for clause in [
        "over (order by a)",
        "over (partition by b)",
        "filter (where a > 1)",
        "filter (where a > 1) over ()",
        "within group (order by a)",
        "ignore nulls over ()",
        "respect nulls over ()",
    ] {
        for (name, kept) in [
            ("position", "\"position\""),
            ("\"position\"", "\"position\""),
            ("pg_catalog.position", "pg_catalog.position"),
        ] {
            let sql = |name: &str, plain: &str| {
                body(&format!(
                    "if false then select {name}('l', b) {clause} into n from t; end if;\n\
                     return {plain};"
                ))
            };
            let (got, calls, _) = text(plpgsql_body(&sql(name, "position('l', s)")));
            assert_eq!(got, sql(kept, "POSITION(('l') IN ( s))"));
            assert_eq!(calls, 1);
        }
    }
}

/// That release took the words and dropped them where no OVER came after.
#[test]
fn a_null_treatment_without_over_goes_with_the_call() {
    for words in ["ignore nulls", "respect nulls", "IGNORE /* c */ NULLS"] {
        for name in ["position", "\"position\"", "pg_catalog.position"] {
            let from = format!("select {name}('l', s) {words} + 1, position('x', s) from t");
            let (got, calls, _) = text(sql_body(&from));
            assert_eq!(calls, 2);
            let gap = if words.contains("/*") { "/* c */ " } else { "" };
            let to = format!(
                "select POSITION(('l') IN ( s))  {gap} + 1, POSITION(('x') IN ( s)) from t"
            );
            assert_eq!(got, to);
        }
    }
}

/// A quoted name or a literal may stand right after a word, and what takes
/// its place may not.
#[test]
fn an_edit_keeps_the_word_before_it_apart() {
    for (from, to) in [
        (
            "select\"position\"('l', s)",
            "select POSITION(('l') IN ( s))",
        ),
        (
            "select\"pg_catalog\".\"position\"('l', s)",
            "select POSITION(('l') IN ( s))",
        ),
        (
            "select 1 where 's' = 's'and\"position\"('l', s) = 3",
            "select 1 where 's' = 's'and POSITION(('l') IN ( s)) = 3",
        ),
    ] {
        assert_eq!(text(sql_body(from)), (String::from(to), 1, 0));
    }
    let of = |call: &str| body(&format!("return{call};"));
    let (got, ..) = text(plpgsql_body(&of("\"position\"('l', s)")));
    assert_eq!(got, of(" POSITION(('l') IN ( s))"));
    for (literal, kept) in [
        (
            "'select '\n'position(''l'', s)'",
            " E'select POSITION((''l'') IN ( s))'\n",
        ),
        (
            "'select position(''l'', s)'",
            "'select POSITION((''l'') IN ( s))'",
        ),
    ] {
        let of = |literal: &str| {
            body(&format!(
                "create function f(s text) returns int language sql as{literal};"
            ))
        };
        assert_eq!(text(plpgsql_body(&of(literal))), (of(kept), 1, 0));
    }
}

/// A respelled call is found by its tokens: what stood between them stays.
#[test]
fn a_respelled_call_is_found_whatever_stood_in_it() {
    for call in [
        "position('l', s)",
        "position ('l', s)",
        "position\n('l', s)",
        "position /* c */ ('l', s)",
        "position -- c\n ('l', s)",
        "position(all 'l', s)",
        "position ( all 'l', s)",
        "position( 'l', s) ignore nulls",
        "\"position\" ('l', s)",
        "pg_catalog . position ('l', s)",
    ] {
        let (kept, ..) = text(sql_body(&format!("select {call}")));
        assert!(holds_respelled_call(&kept), "{call}: {kept}");
        let literal = format!("select {call}").replace('\'', "''");
        let nested = body(&format!(
            "create function f(s text) returns int language sql as '{literal}';"
        ));
        let (kept, ..) = text(plpgsql_body(&nested));
        assert!(holds_respelled_call(&kept), "{call}: {kept}");
    }
    for other in [
        "select POSITION('l' IN s)",
        "select POSITION ( 'l' IN s)",
        "select \"position\"((1), 2)",
        "select 1 -- POSITION((a) IN (b))",
        "select XPOSITION((a))",
    ] {
        assert!(!holds_respelled_call(other), "{other}");
    }
}

/// One body for each kind of PL/pgSQL statement that holds an expression
/// or a statement, `@` where the call stands.
#[test]
fn every_kind_of_statement_of_a_body_is_respelled() {
    let stmts = [
        "declare m int := @; begin n := m; end;",
        "n := @;",
        "select @ into n;",
        "select @, 1 into strict n, n from t where @ = 3;",
        "insert into t values (@) returning @ into n;",
        "update t set a = @ where b = 'x' returning @ into strict n;",
        "return @;",
        "return next @;",
        "return query select @;",
        "return query execute 'select ' || @;",
        "if @ = 3 then n := @; elsif @ > 1 then n := @; else n := @; end if;",
        "case @ when 1, @ then n := @; else n := @; end case;",
        "raise notice '% %', @, 2 using hint = 'h' || @;",
        "insert into t values (@);",
        "perform @;",
        "perform @; select @ into n; n := @;",
        "get diagnostics n = row_count; n := @;",
        "assert @ = 3, 'm' || @;",
        "while @ < 3 loop n := @; end loop;",
        "for i in 1..@ loop n := @; end loop;",
        "for i in reverse @..1 loop n := @; end loop;",
        "foreach n in array array[@] loop n := @; end loop;",
        "loop exit when @ = 3; continue when @ = 2; end loop;",
        "execute 'select ' || @ into n using @;",
        "for r in select @ as p from t loop n := @; end loop;",
        "for r in execute 'select 1' using @ loop n := @; end loop;",
        "begin n := @; exception when others then n := @; end;",
        "create table tw (a int check (@ > 0), ts timestamp(7)); n := @;",
        "create view vw as select @ as p;",
    ];
    for s in stmts {
        for name in ["position", "\"position\"", "pg_catalog.position"] {
            let from = body(&s.replace('@', &format!("{name}('l', s)")));
            let to = body(&s.replace('@', "POSITION(('l') IN ( s))"));
            let calls = s.matches('@').count();
            assert_eq!(text(plpgsql_body(&from)), (to, calls, 0));
        }
    }
}

#[test]
fn a_declaration_and_a_cursor_are_respelled() {
    let from = "declare n constant int := position('l', s); \
                c cursor (k int) for select position('l', a) from t where b = k; \
                begin open c(position('l', s)); fetch c into n; close c; return n; end";
    let to = "declare n constant int := POSITION(('l') IN ( s)); \
              c cursor (k int) for select POSITION(('l') IN ( a)) from t where b = k; \
              begin open c(POSITION(('l') IN ( s))); fetch c into n; close c; return n; end";
    assert_eq!(text(plpgsql_body(from)), (String::from(to), 3, 0));
}

/// What a tree copies from its text or points into it with is not compared.
#[test]
fn a_precision_warning_after_a_call_does_not_stop_the_check() {
    for ddl in [
        "create table tw (ts timestamp(7))",
        "create domain dw as timestamp(7)",
        "alter table t add column ts timestamp(7)",
        "alter table t alter column b type timestamp(7)",
        "create schema sw create table tw (ts timestamp(7))",
    ] {
        let of = |call: &str| body(&format!("n := {call}; {ddl};"));
        let (got, ..) = text(plpgsql_body(&of("position('l', s)")));
        assert_eq!(got, of("POSITION(('l') IN ( s))"));
        let sql = |call: &str| format!("select {call}; {ddl}");
        let (got, ..) = text(sql_body(&sql("position('l', s)")));
        assert_eq!(got, sql("POSITION(('l') IN ( s))"));
    }
}

#[test]
fn an_edit_in_the_wrong_place_does_not_pass_the_check() {
    let from = "declare n int := 1; begin n := position('l', s); return n; end";
    let right = "declare n int := 1; begin n := POSITION(('l') IN (s)); return n; end";
    let moved = "declare n int := POSITION(('l') IN (s)); begin n := 1; return n; end";
    let swapped = "declare n int := 1; begin n := POSITION((s) IN ('l')); return n; end";
    assert!(holds(Kind::PlPgSqlBody, from, right));
    assert!(!holds(Kind::PlPgSqlBody, from, moved));
    assert!(!holds(Kind::PlPgSqlBody, from, swapped));
    assert!(!holds(Kind::PlPgSqlBody, from, from));
}

/// The body a static CREATE holds is respelled in its literal, which keeps
/// its quoting where it is one literal.
#[test]
fn a_body_inside_a_body_is_respelled_with_it() {
    let call = "position(''l'', s)";
    let twice = "create function g(s text) returns int language sql as";
    for (from, to) in [
        (
            "$q$ select position('l', s) $q$ /* c */ language sql",
            "$q$ select POSITION(('l') IN ( s)) $q$ /* c */ language sql",
        ),
        (
            &*format!("'select {call}' language sql"),
            "'select POSITION((''l'') IN ( s))' language sql",
        ),
        (
            "E'select position(\\'l\\',\\n s) -- \\\\' language sql",
            "E'select POSITION((''l'') IN (\\n s)) -- \\\\' language sql",
        ),
        (
            "U&'select \\0070osition(''l'', s)' language sql",
            "E'select POSITION((''l'') IN ( s))' language sql",
        ),
        (
            &*format!("'select '\n '{call}' language sql"),
            "E'select POSITION((''l'') IN ( s))'\n language sql",
        ),
        (
            "$$ declare n int := position('l', s);\n begin create table tw (ts timestamp(7)); \
             return n; end $$ language plpgsql",
            "$$ declare n int := POSITION(('l') IN ( s));\n begin create table tw (ts timestamp(7)); \
             return n; end $$ language plpgsql",
        ),
        // two levels
        (
            &*format!("$a$ {twice} $b$ select position('l', s) $b$ $a$ language sql"),
            &*format!("$a$ {twice} $b$ select POSITION(('l') IN ( s)) $b$ $a$ language sql"),
        ),
    ] {
        let of = |literal: &str| {
            body(&format!(
                "create function f(s text) returns int as {literal};\nn := 1;"
            ))
        };
        assert_eq!(text(plpgsql_body(&of(from))), (of(to), 1, 0));
    }
}

fn lines(b: &PlPgSqlBlock) -> Vec<u32> {
    let declared = b.declarations.iter().map(|d| d.line);
    declared
        .chain(b.statements.iter().map(|s| s.line))
        .collect()
}

#[test]
fn every_statement_stays_on_its_line() {
    let bodies = [
        "'select '\n\n '1, position(''l'', s)'",
        "E'select\\n position(\\'l\\', s)'",
        "E'select\n position(\\'l\\', s)'",
        "U&'select\n \\0070osition(''l'', s)'",
        "'select\n position(''l'', s)'",
        "$$select\n position('l', s)$$",
    ];
    let creates: Vec<String> = (bodies.iter())
        .map(|b| format!("create function f(s text) returns int language sql as {b};"))
        .collect();
    let from = body(&creates.join("\nn := position('l', s);\n"));
    let (to, calls, _) = text(plpgsql_body(&from));
    assert_eq!(calls, 11);
    let of = |s: &str, older| match read(Kind::PlPgSqlBody, s, older) {
        Ok((Tree::PlPgSqlBody(b), _)) => lines(&b),
        _ => panic!("{s}"),
    };
    assert_eq!(of(&from, true), of(&to, false));
    assert_eq!(from.lines().count(), to.lines().count());
}

/// A log statement holds no text of its own: its node holds the body.
#[test]
fn a_logged_create_holds_the_respelled_body() {
    use crate::ast::FunctionBody;
    let older = |speaks_mysql| crate::lexer::Dialect {
        older_release: true,
        speaks_mysql,
        backslash_escapes: speaks_mysql,
        ..crate::lexer::Dialect::PG
    };
    let logged = |sql: &str, mysql| parser::parse_older_logged(sql, older(mysql), false, &[]);
    for language in ["sql", "plpgsql"] {
        let of = |call: &str| match language {
            "sql" => format!("select {call}"),
            _ => format!("begin return {call}; end"),
        };
        let sql = format!(
            "create function f(s text) returns int language {language} as $${}$$",
            of("position('l', s)")
        );
        let (stmt, _, calls) = logged(&sql, false).unwrap();
        assert_eq!(calls, 1);
        let Statement::CreateFunction(f) = stmt else {
            panic!("{sql}");
        };
        let (FunctionBody::PlPgSql { src, .. } | FunctionBody::Raw(src)) = f.body;
        assert_eq!(src, of("POSITION(('l') IN ( s))"));
    }
    let (stmt, _, calls) =
        logged("select `position`('l', 'a\\'l'), db.position('l', a)", true).unwrap();
    assert_eq!(calls, 2);
    assert_eq!(
        format!("{stmt}"),
        "SELECT POSITION(('l') IN ('a''l')) AS \"`position`('l', 'a\\'l')\", \
         POSITION(('l') IN (a)) AS \"db.position('l', a)\""
    );
}
