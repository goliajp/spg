//! What a MySQL trigger keeps beside its [`crate::TriggerDef`], in the image
//! from FILE_VERSION 159: `[u32 n]([str table] [str name] [str body]
//! [str definer] [str sql_mode] [str character_set_client]
//! [str collation_connection] [i64 created] × n)`. An older image holds
//! none: no release before it made a MySQL trigger.

use alloc::string::String;
use alloc::vec::Vec;

use crate::codec::{Cursor, write_str, write_u32, write_u64};
use crate::{Catalog, StorageError};

/// A MySQL trigger's body as written and the session it was made in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MysqlTrigger {
    pub body: String,
    /// `user`@`host`, quoted as MySQL shows it.
    pub definer: String,
    pub sql_mode: String,
    pub character_set_client: String,
    pub collation_connection: String,
    /// Microseconds since the epoch.
    pub created: i64,
}

impl Catalog {
    pub(crate) fn write_mysql_triggers(&self, out: &mut Vec<u8>) {
        let made: Vec<_> = (self.triggers.iter())
            .filter_map(|t| t.mysql.as_ref().map(|m| (t, m)))
            .collect();
        write_u32(out, u32::try_from(made.len()).expect("≤ 4G triggers"));
        for (t, m) in made {
            for s in [&t.table, &t.name, &m.body, &m.definer, &m.sql_mode] {
                write_str(out, s);
            }
            write_str(out, &m.character_set_client);
            write_str(out, &m.collation_connection);
            write_u64(out, m.created.cast_unsigned());
        }
    }

    pub(crate) fn read_mysql_triggers(&mut self, cur: &mut Cursor) -> Result<(), StorageError> {
        for _ in 0..cur.read_u32()? {
            let (table, name) = (cur.read_str()?, cur.read_str()?);
            let m = MysqlTrigger {
                body: cur.read_str()?,
                definer: cur.read_str()?,
                sql_mode: cur.read_str()?,
                character_set_client: cur.read_str()?,
                collation_connection: cur.read_str()?,
                created: cur.read_i64()?,
            };
            let made =
                (self.triggers.make_mut().iter_mut()).find(|t| t.table == table && t.name == name);
            if let Some(t) = made {
                t.mysql = Some(m);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use alloc::string::String;
    use alloc::vec::Vec;

    use super::MysqlTrigger;
    use crate::{Catalog, TriggerDef};

    fn trigger(name: &str, mysql: Option<MysqlTrigger>) -> TriggerDef {
        TriggerDef {
            name: String::from(name),
            table: String::from("t"),
            timing: String::from("BEFORE"),
            events: alloc::vec![String::from("INSERT")],
            for_each: String::from("ROW"),
            function: String::new(),
            update_columns: Vec::new(),
            enabled: b'O',
            when_condition: String::new(),
            old_table: String::new(),
            new_table: String::new(),
            mysql,
        }
    }

    #[test]
    fn a_mysql_trigger_reads_back_and_an_image_of_version_158_holds_none() {
        let mut c = Catalog::new();
        let m = MysqlTrigger {
            body: String::from("SET NEW.b = 1"),
            definer: String::from("`root`@`%`"),
            sql_mode: String::from("STRICT_TRANS_TABLES"),
            character_set_client: String::from("utf8mb4"),
            collation_connection: String::from("utf8mb4_0900_ai_ci"),
            created: 1_797_264_903_120_000,
        };
        c.triggers_mut().push(trigger("tr", Some(m.clone())));
        c.triggers_mut().push(trigger("pg", None));
        let back = Catalog::deserialize(&c.serialize()).unwrap();
        let read: Vec<_> = back.triggers().iter().map(|t| t.mysql.clone()).collect();
        assert_eq!(read, [Some(m), None]);
        let older = Catalog::deserialize(&c.serialize_at(158)).unwrap();
        assert!(older.triggers().iter().all(|t| t.mysql.is_none()));
    }
}
