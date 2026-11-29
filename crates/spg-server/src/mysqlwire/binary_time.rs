//! MySQL's binary-protocol TIME value.

/// MySQL's binary TIME: its length, then the sign, days, hours, minutes,
/// seconds and, when there are any, microseconds.
pub(super) fn encode_binary_time(out: &mut Vec<u8>, micros: i64) {
    if micros == 0 {
        out.push(0);
        return;
    }
    let neg = micros < 0;
    let us = micros.unsigned_abs();
    let (days, rest) = (us / 86_400_000_000, us % 86_400_000_000);
    let fields = [
        rest / 3_600_000_000,
        rest / 60_000_000 % 60,
        rest / 1_000_000 % 60,
    ];
    let fraction = rest % 1_000_000;
    out.push(if fraction == 0 { 8 } else { 12 });
    out.push(u8::from(neg));
    out.extend_from_slice(&u32::try_from(days).unwrap_or(u32::MAX).to_le_bytes());
    out.extend(fields.iter().map(|f| u8::try_from(*f).unwrap_or(0)));
    if fraction != 0 {
        out.extend_from_slice(&u32::try_from(fraction).unwrap_or(0).to_le_bytes());
    }
}
