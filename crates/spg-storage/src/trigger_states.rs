//! A trigger's `tgenabled` letter on disk: the byte itself from v128, a
//! fired / did-not-fire flag before it.

#[cfg(test)]
mod tests {
    use crate::{Catalog, TriggerDef};

    fn with_triggers(states: &[u8]) -> Catalog {
        let mut c = Catalog::new();
        for (i, &enabled) in states.iter().enumerate() {
            c.triggers_mut().push(TriggerDef {
                name: alloc::format!("t{i}"),
                table: alloc::string::String::from("w"),
                timing: alloc::string::String::from("AFTER"),
                events: alloc::vec![alloc::string::String::from("INSERT")],
                for_each: alloc::string::String::from("ROW"),
                function: alloc::string::String::from("f"),
                update_columns: alloc::vec::Vec::new(),
                enabled,
                when_condition: alloc::string::String::new(),
                old_table: alloc::string::String::new(),
                new_table: alloc::string::String::new(),
                mysql: None,
            });
        }
        c
    }

    fn states(c: &Catalog) -> alloc::vec::Vec<u8> {
        c.triggers().iter().map(|t| t.enabled).collect()
    }

    #[test]
    fn every_firing_state_survives_a_reload() {
        let c = with_triggers(b"ODRA");
        let back = Catalog::deserialize(&c.serialize()).unwrap();
        assert_eq!(states(&back), b"ODRA");
    }

    #[test]
    fn transition_table_names_survive_a_reload() {
        let mut c = with_triggers(b"O");
        c.triggers_mut()[0].old_table = alloc::string::String::from("gone");
        c.triggers_mut()[0].new_table = alloc::string::String::from("came");
        let back = Catalog::deserialize(&c.serialize()).unwrap();
        let t = &back.triggers()[0];
        assert_eq!(
            (t.old_table.as_str(), t.new_table.as_str()),
            ("gone", "came")
        );
        let older = Catalog::deserialize(&c.serialize_at(130)).unwrap();
        assert_eq!(older.triggers()[0].old_table, "");
    }

    #[test]
    fn an_older_file_keeps_only_whether_a_trigger_fires() {
        let c = with_triggers(b"ODRA");
        let back = Catalog::deserialize(&c.serialize_at(127)).unwrap();
        assert_eq!(states(&back), b"ODOO");
    }
}
