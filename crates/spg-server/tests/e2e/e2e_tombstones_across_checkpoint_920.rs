//! 9.2.0 — a delete or update of a row written before the last checkpoint
//! stays done across a crash, whatever rewrote the table after the
//! checkpoint: the snapshot keeps each row's id, so the redo that follows
//! finds the row it names.

use crate::e2e_drop_column_920::{across_restarts, one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn deletes_after_a_checkpoint_survive_a_crash() {
    let rewrites = [
        "SELECT 1",
        "VACUUM FULL tb",
        "ALTER TABLE tb ALTER COLUMN v TYPE varchar(20)",
        "CLUSTER tb USING tb_pkey",
        "ALTER TABLE tb ADD COLUMN w int DEFAULT 7",
    ];
    for rewrite in rewrites {
        let dir = unique_dir();
        let (child, mut s) = start(&dir);
        ok(&mut s, "CREATE TABLE tb (k int PRIMARY KEY, v text)");
        ok(
            &mut s,
            "INSERT INTO tb SELECT g, 'v' || g FROM generate_series(1, 10) g",
        );
        // a vacuum before the checkpoint leaves the rows' ids apart from
        // their positions
        ok(&mut s, "DELETE FROM tb WHERE k = 2");
        ok(&mut s, "VACUUM tb");
        ok(&mut s, "CHECKPOINT");
        ok(&mut s, rewrite);
        ok(&mut s, "DELETE FROM tb WHERE k <= 4");
        ok(&mut s, "UPDATE tb SET v = 'new' WHERE k = 6");
        ok(&mut s, "BEGIN");
        ok(&mut s, "DELETE FROM tb WHERE k = 7");
        ok(&mut s, "COMMIT");
        ok(&mut s, "BEGIN");
        ok(&mut s, "DELETE FROM tb WHERE k >= 9");
        ok(&mut s, "ROLLBACK");
        let rows = "SELECT count(*), string_agg(k || '=' || v, ',' ORDER BY k) FROM tb";
        let want = "5|5=v5,6=new,8=v8,9=v9,10=v10";
        assert_eq!(one(&mut s, rows), want, "{rewrite}");
        let mut child = across_restarts(&dir, child, |s| {
            assert_eq!(one(s, rows), want, "{rewrite}");
        });
        let _ = child.kill();
        let _ = child.wait();
    }
}
