//! The record checksum is the CRC-32 every earlier release wrote, so a log
//! written before it changed, or by the embedded engine, still replays.

use super::{encode_wal_v3_record, record_crc};

fn sample(n: usize) -> Vec<u8> {
    (0..n as u32)
        .map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8)
        .collect()
}

#[test]
fn every_length_matches_the_crc_spg_crypto_computes() {
    let data = sample(300);
    for start in 0..8 {
        for end in start..data.len() {
            let p = &data[start..end];
            assert_eq!(
                record_crc(None, p),
                spg_crypto::crc32::crc32(p),
                "{start}..{end}"
            );
            let tagged: Vec<u8> = [0x07].iter().chain(p).copied().collect();
            assert_eq!(record_crc(Some(0x07), p), spg_crypto::crc32::crc32(&tagged));
        }
    }
}

#[test]
fn a_v3_record_carries_the_crc_of_its_type_and_payload() {
    let rec = encode_wal_v3_record(0x05, &sample(1000)).unwrap();
    let stored = u32::from_le_bytes(rec[4..8].try_into().unwrap());
    assert_eq!(stored, spg_crypto::crc32::crc32(&rec[8..]));
}
