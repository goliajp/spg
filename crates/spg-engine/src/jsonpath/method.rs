//! Item methods other than the datetime family.

use alloc::rc::Rc;
use alloc::string::String;

use spg_storage::bignum::BigNumeric;

use super::ast::{Method, Node};
use super::exec::{Cx, Fail, Found, R, Res};
use super::item::J;
use super::num::{self, NumIn};
use super::{err, item};
use crate::eval::EvalError;

fn method_err(m: &str, what: &str) -> EvalError {
    err(
        "22036",
        alloc::format!("jsonpath item method .{m}() can only be applied to {what}"),
    )
}

fn invalid_arg(arg: &str, m: &str, ty: &str) -> EvalError {
    err(
        "22036",
        alloc::format!(
            "argument \"{arg}\" of jsonpath item method .{m}() is invalid for type {ty}"
        ),
    )
}

fn nan_or_inf(m: &str) -> EvalError {
    err(
        "22036",
        alloc::format!("NaN or Infinity is not allowed for jsonpath item method .{m}()"),
    )
}

impl Cx<'_> {
    pub(crate) fn method(
        &mut self,
        n: &Node,
        m: Method,
        jb: &J,
        found: Found<'_>,
        unwrap: bool,
    ) -> R {
        match m {
            Method::Type => self.next(n, J::str(jb.type_name()), found),
            Method::Size => {
                let size = match jb {
                    J::Arr(a) => a.len(),
                    _ if !self.lax => {
                        if !self.ignore_structural {
                            return self.fail(err(
                                "22039",
                                "jsonpath item method .size() can only be applied to an array",
                            ));
                        }
                        return Ok(Res::NotFound);
                    }
                    _ => 1,
                };
                self.next(n, J::num(BigNumeric::from_i128(size as i128, 0)), found)
            }
            _ if unwrap && matches!(jb, J::Arr(_)) => self.unwrap_target_array(n, jb, found, false),
            Method::Abs | Method::Floor | Method::Ceiling => {
                let Some(v) = jb.as_num() else {
                    return self.fail(method_err(m.name(), "a numeric value"));
                };
                let v = match m {
                    Method::Abs => num::abs(v),
                    Method::Floor => num::floor(v),
                    _ => num::ceil(v),
                };
                if n.next.is_none() && found.is_none() {
                    return Ok(Res::Ok);
                }
                self.next(n, J::num(v), found)
            }
            Method::Double => {
                let v = match jb {
                    J::Num(v) => {
                        let text = v.to_decimal_str();
                        match num::float8_in(&text) {
                            Ok(_) => J::Num(v.clone()),
                            Err(()) => {
                                return self.fail(invalid_arg(&text, "double", "double precision"));
                            }
                        }
                    }
                    J::Str(s) => match num::float8_in(s) {
                        Ok(f) if f.is_finite() => J::num(num::float8_numeric(f)),
                        Ok(_) => return self.fail(nan_or_inf("double")),
                        Err(()) => return self.fail(invalid_arg(s, "double", "double precision")),
                    },
                    _ => return self.fail(method_err("double", "a string or numeric value")),
                };
                self.next(n, v, found)
            }
            Method::Bigint | Method::Integer => self.int_method(n, m, jb, found),
            Method::Boolean => self.boolean(n, jb, found),
            Method::Number => {
                let v = self.to_numeric(jb, "number")?.0;
                self.next(n, J::num(v), found)
            }
            Method::String => {
                let s = match jb {
                    J::Str(s) => s.clone(),
                    J::Num(v) => Rc::from(v.to_decimal_str().as_str()),
                    J::Bool(b) => Rc::from(if *b { "true" } else { "false" }),
                    J::Dt(d) => Rc::from(super::dt::encode(d).as_str()),
                    _ => {
                        return self.fail(method_err(
                            "string",
                            "a boolean, string, numeric, or datetime value",
                        ));
                    }
                };
                self.next(n, J::Str(s), found)
            }
            Method::Keyvalue => self.keyvalue(n, jb, found),
            Method::Date => self.datetime_method(n, jb, found),
        }
    }

    /// `.number()` / `.decimal()` input: the numeric and its text form
    fn to_numeric(&self, jb: &J, m: &str) -> Result<(BigNumeric, String), Fail> {
        match jb {
            J::Num(v) => Ok(((**v).clone(), v.to_decimal_str())),
            J::Str(s) => match num::numeric_in(s) {
                Some(NumIn::Finite(v)) => Ok((v, String::from(&**s))),
                Some(NumIn::NanOrInf) => self.fail(nan_or_inf(m)),
                None => self.fail(invalid_arg(s, m, "numeric")),
            },
            _ => self.fail(method_err(m, "a string or numeric value")),
        }
    }

    fn int_method(&mut self, n: &Node, m: Method, jb: &J, found: Found<'_>) -> R {
        let (bits, ty) = if m == Method::Bigint {
            (64, "bigint")
        } else {
            (32, "integer")
        };
        let v = match jb {
            J::Num(v) => match num::round_to_int(v, bits) {
                Some(i) => i,
                None => return self.fail(invalid_arg(&v.to_decimal_str(), ty, ty)),
            },
            J::Str(s) => match num::int_in(s, bits) {
                Some(i) => i,
                None => return self.fail(invalid_arg(s, ty, ty)),
            },
            _ => return self.fail(method_err(ty, "a string or numeric value")),
        };
        self.next(n, J::num(BigNumeric::from_i128(i128::from(v), 0)), found)
    }

    fn boolean(&mut self, n: &Node, jb: &J, found: Found<'_>) -> R {
        let b = match jb {
            J::Bool(b) => *b,
            J::Num(v) => {
                let text = v.to_decimal_str();
                match num::int_in(&text, 32) {
                    Some(i) => i != 0,
                    None => return self.fail(invalid_arg(&text, "boolean", "boolean")),
                }
            }
            J::Str(s) => match num::parse_bool(s) {
                Some(b) => b,
                None => return self.fail(invalid_arg(s, "boolean", "boolean")),
            },
            _ => {
                return self.fail(method_err("boolean", "a boolean, string, or numeric value"));
            }
        };
        self.next(n, J::Bool(b), found)
    }

    pub(crate) fn decimal(
        &mut self,
        n: &Node,
        p: Option<&BigNumeric>,
        s: Option<&BigNumeric>,
        jb: &J,
        found: Found<'_>,
        unwrap: bool,
    ) -> R {
        if unwrap && matches!(jb, J::Arr(_)) {
            return self.unwrap_target_array(n, jb, found, false);
        }
        let (mut v, text) = self.to_numeric(jb, "decimal")?;
        if let Some(p) = p {
            let int = |x: &BigNumeric| x.to_i128().and_then(|i| i32::try_from(i).ok());
            let Some(precision) = int(p) else {
                return self.fail(err(
                    "22036",
                    "precision of jsonpath item method .decimal() is out of range for type integer",
                ));
            };
            let scale = match s {
                None => 0,
                Some(s) => match int(s) {
                    Some(s) => s,
                    None => {
                        return self.fail(err(
                            "22036",
                            "scale of jsonpath item method .decimal() is out of range for type integer",
                        ));
                    }
                },
            };
            if !(1..=1000).contains(&precision) {
                return Err(Fail::Hard(err(
                    "22023",
                    alloc::format!("NUMERIC precision {precision} must be between 1 and 1000"),
                )));
            }
            if !(-1000..=1000).contains(&scale) {
                return Err(Fail::Hard(err(
                    "22023",
                    alloc::format!("NUMERIC scale {scale} must be between -1000 and 1000"),
                )));
            }
            match apply_typmod(&v, precision, scale) {
                Some(r) => v = r,
                None => return self.fail(invalid_arg(&text, "decimal", "numeric")),
            }
        }
        self.next(n, J::num(v), found)
    }

    fn keyvalue(&mut self, n: &Node, jb: &J, mut found: Found<'_>) -> R {
        let J::Obj(entries) = jb else {
            return self.fail(err(
                "2203C",
                "jsonpath item method .keyvalue() can only be applied to an object",
            ));
        };
        if entries.is_empty() {
            return Ok(Res::NotFound);
        }
        let id = J::num(BigNumeric::from_i128(i128::from(self.object_id(jb)), 0));
        let mut res = Res::NotFound;
        for (k, v) in entries.iter() {
            res = Res::Ok;
            if n.next.is_none() && found.is_none() {
                break;
            }
            let obj = J::Obj(Rc::new(alloc::vec![
                (Rc::from("id"), id.clone()),
                (Rc::from("key"), J::Str(k.clone())),
                (Rc::from("value"), v.clone()),
            ]));
            let gen_id = self.next_gen_id;
            self.next_gen_id += 1;
            if let Some(cid) = obj.container_id() {
                let offsets = Rc::new(item::container_offsets(&obj));
                self.offsets.insert(cid, offsets);
            }
            self.generated.push(obj.clone());
            let saved = core::mem::replace(&mut self.base, (gen_id, obj.container_id()));
            let r = self.next(n, obj, found.as_deref_mut());
            self.base = saved;
            res = r?;
            if res == Res::Ok && found.is_none() {
                break;
            }
        }
        Ok(res)
    }
}

/// numeric_in under a numeric(p, s) typmod: round to the scale, then the
/// integer digits must fit in p - s; None means it does not fit
fn apply_typmod(v: &BigNumeric, precision: i32, scale: i32) -> Option<BigNumeric> {
    let rounded = if scale >= 0 {
        v.round_to(scale as u16)
    } else {
        let shift = (-scale) as usize;
        let mut ten = String::from("1");
        ten.push_str(&"0".repeat(shift));
        let unit = BigNumeric::from_decimal_str(&ten)?;
        let q = v.div(&unit, 0)?;
        let r = q.mul(&unit);
        let (neg, limbs, _) = r.parts();
        BigNumeric::from_parts(neg, limbs.to_vec(), 0)
    };
    if rounded.is_zero() {
        return Some(rounded);
    }
    let text = rounded.to_decimal_str();
    let (int_part, frac) = text
        .trim_start_matches('-')
        .split_once('.')
        .unwrap_or((&text, ""));
    let int_part = int_part.trim_start_matches(['-', '0']);
    let digits = if int_part.is_empty() {
        -(frac.len() as i64 - frac.trim_start_matches('0').len() as i64)
    } else {
        int_part.len() as i64
    };
    (digits <= i64::from(precision) - i64::from(scale)).then_some(rounded)
}
