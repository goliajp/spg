/// The length of the operator PostgreSQL reads at `at`: the run of operator
/// characters up to a comment start, less a trailing `+` / `-` unless the
/// run holds one of `~ ! @ # % ^ & | ?` (0 when `at` is no operator).
pub(super) fn pg_operator_len(bytes: &[u8], at: usize) -> usize {
    const OP: &[u8] = b"+-*/<>=~!@#%^&|?";
    let mut n = 0;
    while bytes.get(at + n).is_some_and(|c| OP.contains(c)) {
        let pair = (bytes[at + n], bytes.get(at + n + 1).copied());
        if n > 0 && matches!(pair, (b'-', Some(b'-')) | (b'/', Some(b'*'))) {
            break;
        }
        n += 1;
    }
    let run = &bytes[at..at + n];
    if n > 1 && !run.iter().any(|c| b"~!@#%^&|?".contains(c)) {
        while n > 1 && matches!(run[n - 1], b'+' | b'-') {
            n -= 1;
        }
    }
    n
}
