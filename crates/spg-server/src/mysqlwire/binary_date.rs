//! A bound DATE, DATETIME or TIMESTAMP of MySQL's binary protocol: its
//! length, then as much of the year, month, day, hour, minute, second and
//! microseconds as that says. Length 0 is the zero date.

use spg_storage::Value;

/// The value at the head of `buf` as the text the session reads by its
/// `sql_mode`, and how many bytes it took.
pub(super) fn decode(date: bool, buf: &[u8]) -> Result<(Value<'static>, usize), String> {
    let cut = || "truncated date".to_string();
    let len = usize::from(*buf.first().ok_or_else(cut)?);
    let b = buf.get(1..=len).ok_or_else(cut)?;
    let at = |i: usize| b.get(i).copied().unwrap_or(0);
    if !matches!(len, 0 | 4 | 7 | 11) {
        return Err(format!("date of {len} bytes"));
    }
    let year = u16::from_le_bytes([at(0), at(1)]);
    let mut text = format!("{year:04}-{:02}-{:02}", at(2), at(3));
    if !date {
        text += &format!(" {:02}:{:02}:{:02}", at(4), at(5), at(6));
        if len == 11 {
            let micros = u32::from_le_bytes([at(7), at(8), at(9), at(10)]);
            text += &format!(".{micros:06}");
        }
    }
    Ok((Value::text(text), len + 1))
}

/// A DATE as a row sends it.
pub(super) fn encode(out: &mut Vec<u8>, days_since_epoch: i32) {
    let (year, month, day) = super::ymd_from_days_since_epoch(days_since_epoch);
    out.push(4);
    out.extend_from_slice(&year.to_le_bytes());
    out.push(month);
    out.push(day);
}

#[cfg(test)]
mod tests {
    use super::decode;
    use spg_storage::Value;

    #[test]
    fn reads_each_length() {
        let read = |date, buf: &[u8]| decode(date, buf).unwrap();
        let text = |s: &'static str, n| (Value::text(s), n);
        assert_eq!(read(true, &[0, 9]), text("0000-00-00", 1));
        assert_eq!(read(false, &[0]), text("0000-00-00 00:00:00", 1));
        let day = [4, 0xe4, 7, 2, 29];
        assert_eq!(read(true, &day), text("2020-02-29", 5));
        assert_eq!(read(false, &day), text("2020-02-29 00:00:00", 5));
        let instant = [11, 0xe4, 7, 2, 29, 1, 2, 3, 5, 0, 0, 0];
        assert_eq!(
            read(false, &instant),
            text("2020-02-29 01:02:03.000005", 12)
        );
        assert!(decode(true, &[4, 1]).is_err());
        assert!(decode(true, &[5, 0, 0, 0, 0, 0]).is_err());
    }
}
