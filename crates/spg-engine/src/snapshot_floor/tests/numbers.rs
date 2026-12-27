//! A snapshot installed beside another handle's open block: no table made
//! after it takes the number of a table that block made.

use super::{REPEATABLE_READ, begin, run, run_in, three};

#[test]
fn an_installed_snapshot_gives_no_number_a_block_has() {
    let (mut a, _b, mut c) = three();
    let image = c.enter_read().snapshot();
    let tx = begin(&mut a, REPEATABLE_READ);
    run_in(&mut a, tx, "CREATE TABLE a1 (i int)");
    c.enter_write().install_snapshot(&image).unwrap();
    run(&mut c, "CREATE TABLE c1 (i int)");
    let of_block = a.tx_catalogs[&tx]
        .copy
        .catalog
        .get("a1")
        .expect("a1")
        .rel_id();
    let committed = c.enter_read().catalog().get("c1").expect("c1").rel_id();
    assert_ne!(of_block, committed);
}
