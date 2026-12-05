use super::*;

/// A filter that knows tables `(key, oid, parent)`.
fn knowing(tables: &[(&str, u32, Option<&str>)]) -> PublicationFilter {
    let mut f = PublicationFilter::default();
    f.read_catalog(
        (tables.iter())
            .map(|(k, o, p)| ((*k).to_string(), *o, p.map(str::to_string)))
            .collect(),
    );
    f
}

fn subscribe(f: &mut PublicationFilter, tables: &[(u32, u64)], resume: u64) {
    let tables = tables.iter().map(|(o, at)| (o.to_string(), *at)).collect();
    f.subscribe(&tables, resume);
}

#[test]
fn publication_filter_accept_all_matches_everything() {
    let f = PublicationFilter::accept_all();
    assert!(f.accepts_owner("t1"));
    assert!(f.accepts_owner("anything"));
}

#[test]
fn publication_filter_for_tables_allow_list() {
    let mut f = knowing(&[("t1", 1, None), ("t2", 2, None), ("t3", 3, None)]);
    f.allow.extend([1, 3]);
    assert!(f.accepts_owner("t1"));
    assert!(!f.accepts_owner("t2"));
    assert!(f.accepts_owner("t3"));
    f.schemas.insert("sa".to_string());
    assert!(f.accepts_owner("sa\0t9") && f.accepts_owner("sa.t9"));
    assert!(!f.accepts_owner("sb.t9"));
}

#[test]
fn publication_filter_all_tables_except_deny_list() {
    let mut f = knowing(&[("bad", 1, None), ("good", 2, None)]);
    f.deny_sets.push(HashSet::from([1]));
    assert!(!f.accepts_owner("bad"));
    assert!(f.accepts_owner("good"));
    assert!(f.accepts_owner("made_later"));
}

#[test]
fn publication_filter_or_combines_multiple_scopes() {
    // FOR TABLE t1, and FOR ALL TABLES EXCEPT bad
    let mut f = knowing(&[("t1", 1, None), ("bad", 2, None), ("other", 3, None)]);
    f.allow.insert(1);
    f.deny_sets.push(HashSet::from([2]));
    assert!(f.accepts_owner("t1"));
    assert!(f.accepts_owner("other"));
    assert!(!f.accepts_owner("bad"));
}

#[test]
fn subscribed_tables_narrow_the_publications_and_late_ones_are_named() {
    let mut f = knowing(&[("t", 1, None), ("sa\0u", 2, None), ("v", 3, None)]);
    f.any_all_tables = true;
    subscribe(&mut f, &[(1, 0), (2, 90)], 50);
    assert!(f.accepts_owner("t") && f.accepts_owner("sa\0u") && f.accepts_owner("sa.u"));
    assert!(
        !f.accepts_owner("v"),
        "a published table the subscriber lacks"
    );
    assert!(!f.accepts_owner("w"), "nor one made since");
    assert_eq!(f.late_at("t"), None);
    assert_eq!(f.late_at("sa.u"), Some(90));
    subscribe(&mut f, &[(1, 0), (2, 90)], 90);
    assert_eq!(
        f.late_at("sa\0u"),
        None,
        "copied at the position it resumes from"
    );
}

#[test]
fn a_table_is_followed_by_oid_through_a_rename_and_a_move() {
    let mut f = knowing(&[("t", 1, None), ("u", 2, None)]);
    f.allow.extend([1, 2]);
    subscribe(&mut f, &[(1, 0), (2, 90)], 50);
    assert!(!f.knows("t2"));
    f.read_catalog(vec![("t2".into(), 1, None), ("other\0u".into(), 2, None)]);
    assert!(f.knows("t2") && !f.knows("t"));
    assert!(f.accepts_owner("t2") && f.accepts_owner("other.u"));
    assert_eq!(f.late_at("other\0u"), Some(90));
    assert!(!f.accepts_owner("t"), "the old name is no table now");
}

#[test]
fn a_partition_family_matches_writes_through_the_parent_and_to_a_leaf() {
    let mut f = knowing(&[("m", 1, None), ("m1", 2, Some("m")), ("m2", 3, Some("m"))]);
    f.allow.insert(1);
    assert!(f.accepts_owner("m2"), "a partition of a published table");
    // subscribed by its leaves, one of them copied late
    subscribe(&mut f, &[(2, 90), (3, 0)], 50);
    assert!(f.accepts_owner("m") && f.accepts_owner("m1") && f.accepts_owner("m2"));
    assert_eq!(f.late_at("m1"), Some(90));
    assert_eq!(f.late_at("m2"), None, "its sibling's copy is not its own");
    assert_eq!(f.late_at("m"), Some(90));
    // subscribed through the root
    subscribe(&mut f, &[(1, 90)], 50);
    assert!(f.accepts_owner("m1"));
    assert_eq!(f.late_at("m1"), Some(90));
    assert!(!f.accepts_owner("t"));
}
