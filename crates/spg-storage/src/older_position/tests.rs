use alloc::string::ToString;

use super::*;

#[test]
fn a_text_that_cannot_be_checked_stops_the_load_and_names_its_object() {
    let kept = Kept {
        object: String::from("routine f(integer)"),
        remake: &|x| format!("CREATE OR REPLACE FUNCTION f(integer) {x}"),
    };
    let text = "select position(a, b)";
    let stopped = keep(&kept, text, Respelled::Unverified { expr_calls: 1 })
        .unwrap_err()
        .to_string();
    assert!(
        stopped.contains("routine f(integer) calls position"),
        "{stopped}"
    );
    assert!(
        stopped.ends_with("CREATE OR REPLACE FUNCTION f(integer) select position(a, b)"),
        "{stopped}"
    );
    for same in [Respelled::Unparsed, Respelled::Unchanged] {
        assert_eq!(keep(&kept, text, same).unwrap(), None);
    }
}

fn fixture(file: &str) -> Vec<u8> {
    let path = std::format!(
        "{}/../../xtests/upgrade-fixtures/position-910/{file}",
        env!("CARGO_MANIFEST_DIR")
    );
    std::fs::read(path).unwrap()
}

fn image(name: &str) -> Vec<u8> {
    let held = fixture(&format!("{name}/d.spgdb"));
    let at = held.windows(8).position(|w| w == b"SPGDB001").unwrap();
    if at == 0 {
        return held;
    }
    let len = u32::from_le_bytes(held[at - 4..at].try_into().unwrap()) as usize;
    held[at..at + len].to_vec()
}

/// Every text of the objects made with one spelling, `_x` for its suffix.
fn texts(cat: &Catalog, x: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut add = |kind: &str, name: &str, text: Option<&String>| {
        let ours = name.split('_').nth(1) == Some(x);
        if let Some(text) = text.filter(|t| ours && t.to_lowercase().contains("position")) {
            let line = format!("{kind} {name}: {text}");
            found.push(line.replace(&format!("_{x}"), "_x"));
        }
    };
    for t in &cat.tables {
        let s = &t.schema;
        for c in &s.columns {
            add("default", &s.name, c.default_text.as_ref());
            add("runtime default", &s.name, c.runtime_default.as_ref());
            add("generated", &s.name, c.generated_stored_expr.as_ref());
        }
        for c in &s.checks {
            add("check", &s.name, Some(&c.expr));
        }
        for p in &s.policies {
            add("using", &s.name, p.using_expr.as_ref());
            add("with check", &s.name, p.with_check_expr.as_ref());
        }
        if let Some(PartitionRole::Parent {
            index_template_sources,
            ..
        }) = &s.partition_role
        {
            for text in index_template_sources {
                add("index of partitions", &s.name, Some(text));
            }
        }
        for i in &t.indices {
            add("index", &i.name, i.expression.as_ref());
            add("index where", &i.name, i.partial_predicate.as_ref());
            for e in &i.extra_expressions {
                add("index part", &i.name, e.as_ref());
            }
        }
    }
    for t in cat.triggers.iter() {
        add("trigger", &t.name, Some(&t.when_condition));
    }
    for r in cat.rules.iter() {
        add("rule", &r.name, Some(&r.when_condition));
        for c in &r.commands {
            add("rule command", &r.name, Some(c));
        }
    }
    for (k, v) in cat.views.iter().filter(|(k, _)| !k.contains("dhv_")) {
        add("view", k, Some(&v.body));
    }
    for (k, body) in cat.materialized_views.iter() {
        add("materialized view", k, Some(body));
    }
    for (k, d) in cat.domain_types.iter() {
        add("domain default", k, d.default.as_ref());
        for c in &d.checks {
            add("domain check", k, Some(&c.expr));
        }
    }
    // the other routines hold strings for EXECUTE, or make these
    for f in (cat.functions.values()).filter(|f| f.name.contains("sq_") || f.name.contains("pq_")) {
        add("routine", &f.name, Some(&f.body));
    }
    found.sort();
    found
}

/// Three spellings of each call, and one text for each.
const RESPELLED: &[&str] = &[
    "check ck_x: (POSITION(('l') IN ( a)) = 3)",
    "check ckadd_x: (POSITION(('l') IN ( a)) = 3)",
    "default addc_x: POSITION(('ll') IN ( 'hello'))",
    "default dc_x: POSITION(('.') IN ( (random())::text))",
    "default dc_x: POSITION(('ll') IN ( 'hello'))",
    "default dset_x: POSITION(('.') IN ( (random())::text))",
    "domain check dm_x: (POSITION(('l') IN ( value)) <> 1)",
    "domain default dm_x: ('x' || POSITION(('ll') IN ( 'hello')))",
    "generated gn_x: POSITION(('l') IN ( a))",
    "index ix_x_e: POSITION(('l') IN ( a))",
    "index of partitions pb_x: CREATE INDEX pb_x_i ON pb_x ((POSITION(('1') IN ( (id)::text))))",
    "index part ix_x_x: POSITION(('l') IN ( a))",
    "index pb_x_1_position_idx: POSITION(('1') IN ( (id)::text))",
    "index pb_x_2_position_idx: POSITION(('1') IN ( (id)::text))",
    "index ux_x_e: POSITION(('l') IN ( a))",
    "index where ix_x_p: (POSITION(('l') IN ( a)) = 3)",
    "materialized view mv_x: SELECT id, POSITION(('l') IN ( a)) AS p FROM base",
    "routine pq_x:  declare d int := POSITION(('l') IN ( s)); begin if POSITION(('l') IN ( s)) = 3 then return 10 * d + POSITION(('l') IN ( s)); end if; return d; end ",
    "routine sq_x:  select POSITION(('l') IN ( s)) ",
    "rule command iv_x_r: INSERT INTO log VALUES ('instead_x', POSITION(('l') IN ( new.a)))",
    "rule command ru_x_r: INSERT INTO log VALUES ('rule_x', POSITION(('l') IN ( new.a)))",
    "rule ru_x_r: (POSITION(('l') IN ( new.a)) = 3)",
    "runtime default addc_x: POSITION(('ll') IN ( 'hello'))",
    "runtime default dc_x: POSITION(('.') IN ( (random())::text))",
    "runtime default dc_x: POSITION(('ll') IN ( 'hello'))",
    "runtime default dset_x: POSITION(('.') IN ( (random())::text))",
    "trigger tr_x_t: (POSITION(('l') IN ( new.a)) = 3)",
    "using rl_x: (POSITION(('l') IN ( a)) = 3)",
    "view v_x: SELECT id, POSITION(('l') IN ( a)) AS p FROM public.base",
    "view vn_x: SELECT id, POSITION(('o') IN ( (repeat('x', POSITION(('l') IN ( a))) || 'o'))) AS p FROM public.base",
    "with check rl_x: (POSITION(('l') IN ( a)) = 3)",
];

#[test]
fn every_text_of_an_older_image_is_respelled() {
    let cat = Catalog::deserialize(&image("pg-ckpt")).unwrap();
    for x in ["b", "q", "c"] {
        assert_eq!(texts(&cat, x), RESPELLED, "{x}");
    }
}

#[test]
fn a_set_returning_position_beside_a_call_refuses_the_image() {
    for fixture in ["srf-view-ckpt", "srf-body-ckpt", "srf-stored-ckpt"] {
        let refused = Catalog::deserialize(&image(fixture))
            .unwrap_err()
            .to_string();
        assert!(refused.contains("set-returning function"), "{refused}");
    }
    let cat = Catalog::deserialize(&image("srf-from-ckpt")).unwrap();
    assert!(cat.has_set_returning_position());
    assert_eq!(cat.older_position_calls().len(), 0);
}

/// `srf-objects.statements` was run on 9.1.0 over `srf-objects-ckpt` and
/// left `srf-objects-rewritten-ckpt`, which opens.
#[test]
fn the_refusal_names_the_statements_that_were_run_on_the_older_release() {
    let refused = Catalog::deserialize(&image("srf-objects-ckpt"))
        .unwrap_err()
        .to_string();
    let (_, listed) = refused.split_once("upgrade:\n").unwrap();
    let statements: Vec<&str> = (listed.lines())
        .map(|line| line.split_once(": ").unwrap().1)
        .collect();
    let run = String::from_utf8(fixture("srf-objects.statements")).unwrap();
    assert_eq!(statements, run.lines().collect::<Vec<_>>());
    let cat = Catalog::deserialize(&image("srf-objects-rewritten-ckpt")).unwrap();
    assert!(cat.has_set_returning_position());
}

/// The words that release dropped after a call, and a call written right
/// after a word.
#[test]
fn a_call_beside_words_is_respelled() {
    let cat = Catalog::deserialize(&image("words-ckpt")).unwrap();
    let body = |name: &str| cat.functions_named(name)[0].body.trim().to_string();
    for (name, want) in [
        ("f_i", "select POSITION(('l') IN ( s))"),
        ("f_r", "begin return POSITION(('l') IN ( s))  ; end"),
        ("f_c", "select POSITION(('l') IN ( s))   + 0"),
        ("f_q", "select POSITION(('l') IN ( s))"),
        ("f_p", "begin return POSITION(('l') IN ( s)); end"),
        ("f_d", "select POSITION(('l') IN ( s))"),
        (
            "f_a",
            "begin if false then create function f_in(s text) returns int language sql as \
             E'select POSITION((''l'') IN ( s))'\n; end if; return 3; end",
        ),
    ] {
        assert_eq!(body(name), want, "{name}");
    }
}
