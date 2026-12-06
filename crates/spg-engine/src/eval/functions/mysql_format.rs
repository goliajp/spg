use alloc::string::{String, ToString};

use spg_storage::Value;

use super::{EvalError, arg_type_list};

#[derive(Clone, Copy)]
enum Grouping {
    None,
    Thousands(char),
    Indian,
}

#[derive(Clone, Copy)]
struct Locale {
    decimal: char,
    grouping: Grouping,
}

const EN_US: Locale = Locale {
    decimal: '.',
    grouping: Grouping::Thousands(','),
};

impl Locale {
    fn lookup(value: &str) -> Option<Self> {
        use Grouping::{Indian, None as Ungrouped, Thousands};
        let (decimal, grouping) = match value.to_ascii_lowercase().as_str() {
            "ar_ae" | "ar_bh" | "ar_dz" | "ar_eg" | "ar_in" | "ar_iq" | "ar_jo" | "ar_kw"
            | "ar_lb" | "ar_ly" | "ar_ma" | "ar_om" | "ar_qa" | "ar_sd" | "ar_sy" | "ar_tn"
            | "ar_ye" | "en_au" | "en_ca" | "en_gb" | "en_nz" | "en_ph" | "en_us" | "en_za"
            | "en_zw" | "es_do" | "es_gt" | "es_hn" | "es_mx" | "es_ni" | "es_pa" | "es_pe"
            | "es_pr" | "es_sv" | "es_us" | "gu_in" | "he_il" | "hi_in" | "ja_jp" | "ko_kr"
            | "ms_my" | "th_th" | "ur_pk" | "zh_cn" | "zh_hk" | "zh_tw" => ('.', Thousands(',')),
            "ar_sa" | "sr_rs" => ('.', Ungrouped),
            "be_by" | "da_dk" | "de_be" | "de_de" | "de_lu" | "es_ar" | "es_bo" | "es_cl"
            | "es_co" | "es_ec" | "es_es" | "es_py" | "es_uy" | "es_ve" | "fo_fo" | "hu_hu"
            | "id_id" | "is_is" | "lt_lt" | "mn_mn" | "nb_no" | "no_no" | "ro_ro" | "ru_ua"
            | "sq_al" | "tr_tr" | "uk_ua" | "vi_vn" => (',', Thousands('.')),
            "bg_bg" => (',', Thousands('\0')),
            "ca_es" | "de_at" | "el_gr" | "eu_es" | "fr_be" | "fr_ca" | "fr_ch" | "fr_fr"
            | "fr_lu" | "gl_es" | "hr_hr" | "it_it" | "nl_be" | "nl_nl" | "pl_pl" | "pt_br"
            | "pt_pt" | "sl_si" => (',', Ungrouped),
            "cs_cz" | "es_cr" | "et_ee" | "fi_fi" | "lv_lv" | "mk_mk" | "ru_ru" | "sk_sk"
            | "sv_fi" | "sv_se" => (',', Thousands(' ')),
            "de_ch" => ('.', Thousands('\'')),
            "en_in" | "ta_in" | "te_in" => ('.', Indian),
            "it_ch" | "rm_ch" => (',', Thousands('\'')),
            _ => return None,
        };
        Some(Self { decimal, grouping })
    }

    fn from_arg(value: Option<&Value<'_>>, ctx: &super::EvalContext<'_>) -> Self {
        let Some(value) = value else {
            return EN_US;
        };
        let name = match value {
            Value::Null => alloc::borrow::Cow::Borrowed("NULL"),
            _ => super::super::strings::value_to_format_text_styled_ref(value, &ctx.render_style),
        };
        Self::lookup(&name).unwrap_or_else(|| {
            crate::mysql_truncation::note_warning(
                1649,
                &alloc::format!("Unknown locale: '{name}'"),
            );
            EN_US
        })
    }
}

pub(super) fn format_number(
    args: &[Value<'_>],
    ctx: &super::EvalContext<'_>,
) -> Result<Value<'static>, EvalError> {
    let locale = Locale::from_arg(args.get(2), ctx);
    if matches!(args[0], Value::Null) {
        return Ok(Value::Null);
    }
    let decimals = match &args[1] {
        Value::Null => return Ok(Value::Null),
        Value::SmallInt(n) => i64::from(*n),
        Value::Int(n) => i64::from(*n),
        Value::BigInt(n) => *n,
        Value::Float(n) if ctx.mysql_dialect => crate::eval::math::f64_round_half_even(*n) as i64,
        Value::Real(n) if ctx.mysql_dialect => {
            crate::eval::math::f64_round_half_even(f64::from(*n)) as i64
        }
        Value::Text(s) | Value::BpChar(s) if ctx.mysql_dialect => {
            super::super::mysql_numbers::mysql_cast_integer_text(s, false)?.clamp(0, 30) as i64
        }
        n @ (Value::Numeric { .. } | Value::NumericBig(_)) if ctx.mysql_dialect => {
            super::super::binop::value_to_bignum(n)
                .and_then(|n| n.round_to(0).to_i128())
                .ok_or_else(|| super::wrong_arity("format", args))?
                .clamp(0, 30) as i64
        }
        other => {
            return Err(EvalError::TypeMismatch {
                detail: alloc::format!(
                    "format() decimals must be integer, got {}",
                    crate::conversions::pg_type_name_for_error_opt(other.data_type())
                ),
            });
        }
    }
    .clamp(0, 30) as u16;

    let rounded = match &args[0] {
        Value::Float(n) => fixed_double(*n, decimals, ctx),
        Value::Real(n) => fixed_double(f64::from(*n), decimals, ctx),
        Value::Text(s) | Value::BpChar(s) if ctx.mysql_dialect => fixed_double(
            super::super::mysql_numbers::mysql_double_of(s),
            decimals,
            ctx,
        ),
        value => crate::eval::binop::value_to_bignum(value)
            .ok_or_else(|| EvalError::WrongArity {
                name: String::from("format"),
                types: arg_type_list(args),
            })?
            .round_to(decimals)
            .to_decimal_str(),
    };
    Ok(Value::text(group_digits(&rounded, locale)))
}

fn fixed_double(n: f64, decimals: u16, ctx: &super::EvalContext<'_>) -> String {
    let factor = libm::pow(10.0, f64::from(decimals));
    let scaled = n * factor;
    if ctx.mysql_dialect {
        let rounded = if scaled.is_finite() {
            crate::eval::math::f64_round_half_even(scaled) / factor
        } else {
            n
        };
        let mut text = rounded.to_string();
        if rounded.is_finite() && decimals != 0 {
            let fraction_len = match text.find('.') {
                Some(point) => text.len() - point - 1,
                None => {
                    text.push('.');
                    0
                }
            };
            let decimals = usize::from(decimals);
            if fraction_len > decimals {
                text.truncate(text.len() - (fraction_len - decimals));
            } else {
                text.extend(core::iter::repeat_n('0', decimals - fraction_len));
            }
        }
        return text;
    }
    let rounded = crate::eval::math::f64_round_half_away(scaled);
    let sign = if rounded < 0.0 { "-" } else { "" };
    let width = usize::from(decimals) + 1;
    let mut digits = alloc::format!("{:0width$.0}", rounded.abs());
    if decimals != 0 {
        digits.insert(digits.len() - usize::from(decimals), '.');
    }
    alloc::format!("{sign}{digits}")
}

fn group_digits(number: &str, locale: Locale) -> String {
    let (sign, body) = number
        .strip_prefix('-')
        .map_or(("", number), |rest| ("-", rest));
    let (integer, fraction) = body.split_once('.').map_or((body, ""), |(i, f)| (i, f));
    let mut out = sign.to_string();
    for (i, digit) in integer.chars().enumerate() {
        if i > 0 {
            let remaining = integer.len() - i;
            match locale.grouping {
                Grouping::Thousands(separator) if remaining.is_multiple_of(3) => {
                    out.push(separator)
                }
                Grouping::Indian if remaining >= 3 && (remaining - 3).is_multiple_of(2) => {
                    out.push(',')
                }
                _ => {}
            }
        }
        out.push(digit);
    }
    if !fraction.is_empty() {
        out.push(locale.decimal);
        out.push_str(fraction);
    }
    out
}
