//! `DROP OWNED BY`: the objects a role owns in this database dropped, each
//! kind through its own `DROP` with the statement's CASCADE or RESTRICT,
//! and every privilege granted to the role revoked.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::RoutineKind;
use spg_storage::NonTableKind;

use crate::{Engine, EngineError};

impl Engine {
    pub(crate) fn drop_owned(&mut self, role: &str, cascade: bool) -> Result<(), EngineError> {
        let owns = |o: Option<&str>| o.is_some_and(|o| o.eq_ignore_ascii_case(role));
        let cat = self.active_catalog();
        let views: Vec<String> = cat
            .views_all()
            .keys()
            .filter(|k| owns(cat.object_owner(NonTableKind::View, k)))
            .cloned()
            .collect();
        let (matviews, tables): (Vec<String>, Vec<String>) = cat
            .table_names()
            .into_iter()
            .filter(|k| {
                cat.get(k)
                    .is_some_and(|t| owns(t.schema().owner.as_deref()))
            })
            .partition(|k| cat.materialized_views().contains_key(k));
        let functions: Vec<(String, Option<Vec<String>>)> = cat
            .functions()
            .values()
            .filter(|f| owns(f.owner.as_deref()))
            .map(|f| {
                let args = spg_storage::signature::input_args(&f.args_repr);
                (f.name.clone(), Some(spg_storage::function_arg_types(&args)))
            })
            .collect();
        let aggregates: Vec<(String, Vec<String>)> = cat
            .aggregates()
            .filter(|a| owns(a.owner.as_deref()))
            .map(|a| {
                let args = spg_storage::signature::input_args(&a.args_repr);
                (a.name.clone(), spg_storage::function_arg_types(&args))
            })
            .collect();
        let of_kind = |kind: NonTableKind, keys: Vec<&String>| -> Vec<String> {
            keys.into_iter()
                .filter(|k| owns(cat.object_owner(kind, k)))
                .cloned()
                .collect()
        };
        let mut types = of_kind(NonTableKind::EnumType, cat.enum_types().keys().collect());
        types.extend(of_kind(
            NonTableKind::CompositeType,
            cat.composite_types().keys().collect(),
        ));
        let domains = of_kind(
            NonTableKind::DomainType,
            cat.domain_types().keys().collect(),
        );
        let schemas: Vec<String> = cat
            .user_schemas()
            .iter()
            .filter(|s| owns(cat.schema_owner(s)))
            .cloned()
            .collect();
        let dropped = (|| {
            self.exec_drop_view(&views, true, cascade)?;
            self.exec_drop_materialized_view(&matviews, true)?;
            self.exec_drop_table(tables, true, cascade)?;
            let cat = self.active_catalog();
            let sequences: Vec<String> = cat
                .sequences_all()
                .iter()
                .filter(|(_, d)| owns(d.owner.as_deref()))
                .map(|(k, _)| k.clone())
                .collect();
            self.exec_drop_sequence(&sequences, true)?;
            self.exec_drop_aggregates(&aggregates, true, cascade)?;
            self.exec_drop_function(RoutineKind::Function, &functions, true, cascade)?;
            self.exec_drop_type(&types, true, cascade)?;
            self.exec_drop_domain(&domains, true, cascade)?;
            self.exec_drop_schema(&schemas, true, cascade)
        })();
        if let Err(e) = dropped {
            return Err(desired_objects(e));
        }
        self.active_catalog_mut().revoke_role_grants(role);
        Ok(())
    }
}

/// A dependency refusal of one of the drops, worded as PostgreSQL words the
/// refusal of the whole set.
fn desired_objects(e: EngineError) -> EngineError {
    let msg = alloc::format!("{e}");
    let Some(head_end) = msg.find(" because other objects depend on it") else {
        return e;
    };
    let rest = &msg[head_end + " because other objects depend on it".len()..];
    EngineError::Raised {
        sqlstate: alloc::borrow::Cow::Borrowed("2BP01"),
        message: alloc::format!(
            "cannot drop desired object(s) because other objects depend on them{rest}"
        ),
    }
}
