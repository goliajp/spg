//! A message's text as the wire sends it.

/// A message split as the wire sends it: primary text, DETAIL, HINT (SQLERRM reads the first).
pub fn split_detail_and_hint(msg: &str) -> (&str, Option<&str>, Option<&str>) {
    let (msg, hint) = match msg.split_once("\nHINT:  ") {
        Some((m, h)) => (m, Some(h)),
        None => (msg, None),
    };
    // written either inline or on a line of its own, as psql prints it
    match msg
        .split_once("\nDETAIL:  ")
        .or_else(|| msg.split_once(" DETAIL: "))
    {
        Some((m, d)) => (m, Some(d), hint),
        None => (msg, None, hint),
    }
}

/// PG's 23505 / 23P01 text has no ` on table "t"`; the engine appends it to lift the table field.
pub fn without_table_suffix<'a>(sqlstate: &str, msg: &'a str) -> &'a str {
    match (sqlstate, msg.find(" on table \"")) {
        ("23505" | "23P01", Some(cut)) => &msg[..cut],
        _ => msg,
    }
}
