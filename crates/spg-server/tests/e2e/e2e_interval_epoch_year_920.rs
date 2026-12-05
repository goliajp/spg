use crate::common::ChildGuard;
use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn interval_epoch_counts_whole_years_and_remaining_months_separately() {
    let (child, mut client) = start(&unique_dir());
    let _child = ChildGuard(child);
    for (interval, expected) in [
        ("1 year", "31557600.000000"),
        ("13 months", "34149600.000000"),
        ("1 year 2 mons 3 days", "37000800.000000"),
        ("1 month", "2592000.000000"),
        ("-13 months 1 day -0.125 seconds", "-34063200.125000"),
    ] {
        let sql = format!("SELECT extract(epoch FROM interval '{interval}')");
        assert_eq!(ok(&mut client, &sql), [expected], "{sql}");
    }
    assert_eq!(
        ok(&mut client, "SELECT date_part('epoch', interval '1 year')"),
        ["31557600"]
    );
}
