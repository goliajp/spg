//! v7.39 (tz epic) — named IANA timezones end to end: SET validation
//! + canonicalisation, per-value DST rendering, wall-clock input in
//! the session zone, AT TIME ZONE both directions, EXTRACT(timezone).
//! Every expected value is the live PG18 oracle's output.

use spg_engine::{Engine, QueryResult};

fn engine() -> Engine {
    let mut e = Engine::new();
    e.set_tz_fns(
        spg_tzif::tz_offset_at,
        spg_tzif::tz_local_to_utc,
        spg_tzif::tz_canonical,
        spg_tzif::tz_abbrev_at,
    );
    e.set_tz_abbrev_fns(spg_tzif::tz_abbrev_meaning, spg_tzif::tz_zone_abbrevs);
    e
}

fn text_of(e: &mut Engine, sql: &str) -> String {
    match e.execute(sql).unwrap() {
        QueryResult::Rows { rows, .. } => spg_engine::eval::value_to_text(&rows[0].values[0]),
        other => panic!("{sql}: {other:?}"),
    }
}

#[test]
fn named_zone_set_validates_and_canonicalises() {
    let mut e = engine();
    e.execute("SET timezone = 'asia/tokyo'").unwrap();
    assert_eq!(e.session_param("timezone"), Some("Asia/Tokyo"));
    e.execute("SET timezone = 'utc'").unwrap();
    assert_eq!(e.session_param("timezone"), Some("UTC"));
    let err = e.execute("SET timezone = 'Bogus/Zone'").unwrap_err();
    assert!(
        format!("{err}").contains("invalid value for parameter \"TimeZone\""),
        "got {err}"
    );
}

#[test]
fn tstz_cast_renders_per_value_dst_offsets() {
    let mut e = engine();
    e.execute("SET timezone = 'America/New_York'").unwrap();
    // One session, two instants, two offsets (winter -05, summer -04).
    assert_eq!(
        text_of(
            &mut e,
            "SELECT (TIMESTAMPTZ '2024-01-15 12:00:00+00')::text"
        ),
        "2024-01-15 07:00:00-05"
    );
    assert_eq!(
        text_of(
            &mut e,
            "SELECT (TIMESTAMPTZ '2024-07-15 12:00:00+00')::text"
        ),
        "2024-07-15 08:00:00-04"
    );
}

#[test]
fn offsetless_tstz_literal_reads_session_wall_clock() {
    let mut e = engine();
    e.execute("SET timezone = 'America/New_York'").unwrap();
    assert_eq!(
        text_of(&mut e, "SELECT (TIMESTAMPTZ '2024-07-15 12:00:00')::text"),
        "2024-07-15 12:00:00-04"
    );
    // Trailing zone name localises there instead.
    assert_eq!(
        text_of(
            &mut e,
            "SELECT (TIMESTAMPTZ '2024-07-15 12:00 Asia/Tokyo')::text"
        ),
        "2024-07-14 23:00:00-04"
    );
}

#[test]
fn at_time_zone_both_directions_and_extract() {
    let mut e = engine();
    e.execute("SET timezone = 'America/New_York'").unwrap();
    // naive AT ZONE -> timestamptz (rendered in the session zone).
    assert_eq!(
        text_of(
            &mut e,
            "SELECT (TIMESTAMP '2024-07-15 12:00' AT TIME ZONE 'Asia/Tokyo')::text"
        ),
        "2024-07-14 23:00:00-04"
    );
    // tstz AT ZONE -> naive wall clock in that zone.
    assert_eq!(
        text_of(
            &mut e,
            "SELECT TIMESTAMPTZ '2024-07-15 12:00+00' AT TIME ZONE 'Asia/Tokyo'"
        ),
        "2024-07-15 21:00:00"
    );
    assert_eq!(
        text_of(
            &mut e,
            "SELECT EXTRACT(timezone FROM TIMESTAMPTZ '2024-07-15 12:00+00')"
        ),
        "-14400"
    );
}

/// v7.39 (round 502) — the timezone catalogues are listable.
///
/// `pg_timezone_names` lists the zones of the host's tree as PG 18 lists
/// the same tree: every zone file, its links included, outside the
/// `posix/` and `right/` copies (487 on a Debian 13 tree, as PG's). The
/// test walks the tree itself and compares.
#[test]
fn round502_timezone_catalogues_list_canonical_zones() {
    let mut e = engine();
    e.set_tz_all_fn(spg_tzif::tz_all_at);

    let n: i64 = text_of(&mut e, "SELECT count(*) FROM pg_timezone_names")
        .parse()
        .unwrap();
    // a host with no tzdata legitimately has none
    let Some(root) = ["/usr/share/zoneinfo", "/usr/lib/zoneinfo", "/etc/zoneinfo"]
        .into_iter()
        .map(std::path::Path::new)
        .find(|p| p.is_dir())
    else {
        assert_eq!(n, 0);
        return;
    };
    fn walk(root: &std::path::Path, dir: &std::path::Path, out: &mut Vec<String>) {
        for entry in std::fs::read_dir(dir).unwrap().flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(root, &path, out);
            } else if std::fs::read(&path).is_ok_and(|b| b.starts_with(b"TZif")) {
                let rel = path
                    .strip_prefix(root)
                    .unwrap()
                    .to_string_lossy()
                    .into_owned();
                if !rel.starts_with("posix/") && !rel.starts_with("right/") {
                    out.push(rel);
                }
            }
        }
    }
    let mut files = Vec::new();
    walk(root, root, &mut files);
    files.sort();
    let QueryResult::Rows { rows, .. } = e
        .execute("SELECT name FROM pg_timezone_names ORDER BY name COLLATE \"C\"")
        .unwrap()
    else {
        panic!("no rows");
    };
    let listed: Vec<String> = rows
        .iter()
        .map(|r| spg_engine::eval::value_to_text(&r.values[0]))
        .collect();
    assert_eq!(listed, files);
    // A deprecated alias still resolves — WHERE THE HOST HAS ONE.
    //
    // 9.0.4: this used to name `Asia/Calcutta` outright and was red on
    // any machine whose tzdata omits the `backward` file (a minimal
    // Linux install has `Asia/Kolkata` and not its alias), while the
    // shipped image, which carries its own table, answered it fine. A
    // pin that goes red where the product is right pins the host, not
    // the behaviour — so the alias is taken from what this host lists,
    // and its absence is reported rather than asserted.
    let alias = ["Asia/Calcutta", "US/Pacific", "GB", "Japan"]
        .into_iter()
        .find(|z| {
            text_of(
                &mut e,
                &format!("SELECT count(*) FROM pg_timezone_names WHERE name = '{z}'"),
            ) == "1"
        });
    match alias {
        Some(z) => {
            e.execute(&format!("SET TIME ZONE '{z}'")).unwrap();
            assert_eq!(text_of(&mut e, "SHOW TimeZone"), z);
        }
        None => eprintln!(
            "9.0.4: this host's tzdata lists no deprecated alias, so the \
             alias case is not exercised here (the shipped image carries \
             its own table and does list them)"
        ),
    }

    // Values match PG18 for zones whose offset does not move.
    assert_eq!(
        text_of(
            &mut e,
            "SELECT abbrev FROM pg_timezone_names WHERE name = 'Asia/Tokyo'"
        ),
        "JST"
    );
    assert_eq!(
        text_of(
            &mut e,
            "SELECT is_dst::text FROM pg_timezone_names WHERE name = 'Asia/Tokyo'"
        ),
        "false"
    );
    // And the abbreviation view is keyed by designation, deduplicated.
    let a: i64 = text_of(&mut e, "SELECT count(*) FROM pg_timezone_abbrevs")
        .parse()
        .unwrap();
    assert!(a > 0 && a < n, "abbrevs {a} should dedup below names {n}");
}
