//! A parameter bound as a timestamp, a date or a timestamptz meets the other
//! side of a comparison as a constant of that type does: PostgreSQL 18.6 reads
//! a timestamp or a date beside a timestamptz as a wall clock in the session
//! zone, and a timestamp column beside a timestamptz parameter the same way.
//! The casts written where a constant meets them are written at Parse, before
//! a parameter has a type, so they are written again once it is bound.

use alloc::vec::Vec;

use spg_sql::ast::{Expr, Statement};
use spg_storage::Value;

use crate::{Engine, EngineError};

/// The constant a bound timestamp becomes, typed: as bare text it would be read
/// again beside a timestamptz as an instant in UTC, and the bind-final text the
/// log and the commit queue run would meet an operator as an untyped constant.
/// A release before 9.2.0 bound it as that text, and its log replays so. A date
/// is written with its cast already.
pub(crate) fn zone_free_literal(v: &Value<'static>) -> Result<Expr, EngineError> {
    let e = crate::substitute::value_to_literal_expr_permissive(v.clone())?;
    if !matches!(v, Value::Timestamp(_)) || crate::replay_mode::older_release() {
        return Ok(e);
    }
    crate::substitute::canonical_cast(v)
}

fn zoned(oid: &u32) -> bool {
    matches!(oid, 1082 | 1114 | 1184)
}

impl Engine {
    /// `stmt` with `params` bound as the types `oids` give them (0 or absent
    /// for none), then cast where a bound timestamp, date or timestamptz meets
    /// the other kind. A statement a release before 9.2.0 logged is replayed as
    /// it ran then.
    pub fn bind_parameters(
        &self,
        stmt: &mut Statement,
        params: &[Value<'static>],
        oids: &[u32],
    ) -> Result<(), EngineError> {
        self.bind_parameters_at(stmt, params, oids, true)
    }

    /// [`Self::bind_parameters`], told whether [`Self::binds_zone_sites`] found a
    /// place to cast when the statement was prepared: without one it is not walked.
    /// MySQL has no timestamptz: its DATETIME and TIMESTAMP parameters are bound as
    /// their text, as they were before 9.2.0.
    pub fn bind_parameters_at(
        &self,
        stmt: &mut Statement,
        params: &[Value<'static>],
        oids: &[u32],
        zone_sites: bool,
    ) -> Result<(), EngineError> {
        if self.sess().speaks_mysql {
            let oids: Vec<u32> = oids
                .iter()
                .map(|o| if *o == 1114 { 0 } else { *o })
                .collect();
            return crate::substitute::substitute_placeholders_typed(stmt, params, &oids);
        }
        crate::substitute::substitute_placeholders_typed(stmt, params, oids)?;
        if zone_sites && oids.iter().any(zoned) && !crate::replay_mode::older_release() {
            self.cast_zone_free_operands(stmt);
        }
        Ok(())
    }

    /// Whether binding parameters of the types `oids` gives `stmt` a place where
    /// a timestamp or a date meets a timestamptz, decided once when it is
    /// prepared: the values do not matter, only their types and the columns.
    #[must_use]
    pub fn binds_zone_sites(&self, stmt: &Statement, oids: &[u32]) -> bool {
        if !oids.iter().any(zoned) || self.sess().speaks_mysql {
            return false;
        }
        let probe: Vec<Value<'static>> = (oids.iter())
            .map(|o| match o {
                1082 => Value::Date(0),
                1114 | 1184 => Value::Timestamp(0),
                _ => Value::Null,
            })
            .collect();
        let mut bound = stmt.clone();
        // a statement with more placeholders than types is walked at every bind
        if crate::substitute::substitute_placeholders_typed(&mut bound, &probe, oids).is_err() {
            return true;
        }
        let mut cast = bound.clone();
        self.cast_zone_free_operands(&mut cast);
        cast != bound
    }
}

impl Engine {
    /// What a SQL PREPARE keeps for EXECUTE to bind by: the declared types with the
    /// inferred ones beside them, and whether a bound one meets the other kind, when a
    /// timestamp, date or timestamptz is declared; nothing otherwise.
    pub(crate) fn zone_bind(
        &self,
        body: &Statement,
        declared: &[alloc::string::String],
        inferred: Vec<u32>,
    ) -> (Vec<u32>, bool) {
        let zoned: Vec<u32> = declared.iter().map(|t| declared_zone_oid(t)).collect();
        if !zoned.iter().any(|o| *o != 0) {
            return (Vec::new(), false);
        }
        let mut oids = crate::describe_prepared::inferred_bind_oids(inferred);
        oids.resize(oids.len().max(zoned.len()), 0);
        for (o, z) in oids.iter_mut().zip(&zoned) {
            if *z != 0 {
                *o = *z;
            }
        }
        // the body as EXECUTE binds it, after its pre-passes
        let mut ready = body.clone();
        self.preprocess_rest(&mut ready);
        let sites = self.binds_zone_sites(&ready, &oids);
        (oids, sites)
    }
}

/// The oid of a declared parameter type that reads by the session zone, 0 for any other.
pub(crate) fn declared_zone_oid(ty: &str) -> u32 {
    let bare = crate::prepared_params::without_modifier(ty);
    match crate::conversions::type_name_to_data_type(&bare) {
        Some(spg_storage::DataType::Timestamp) => 1114,
        Some(spg_storage::DataType::Timestamptz) => 1184,
        Some(spg_storage::DataType::Date) => 1082,
        _ => 0,
    }
}
