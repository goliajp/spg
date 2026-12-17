use super::*;

fn build_rows(n: u64) -> Vec<(u64, Vec<u8>)> {
    (0..n)
        .map(|i| {
            let payload = format!("row-{i}").into_bytes();
            (i * 2 + 1, payload) // sparse keys to exercise binary search
        })
        .collect()
}

#[test]
fn brin_summaries_derive_matches_per_page_pk_ranges() {
    // Encode 200 rows over a few pages; derive BRIN summaries
    // and assert each page's [min_key, max_key] envelopes
    // every key in that page.
    let rows = build_rows(200);
    let expected: Vec<u64> = rows.iter().map(|(k, _)| *k).collect();
    let (v1_bytes, meta) =
        encode_segment(rows.into_iter(), 0.01, SEGMENT_PAGE_BYTES).expect("encode");
    let summaries = derive_brin_summaries(&v1_bytes).expect("derive");
    assert_eq!(summaries.len(), meta.num_pages as usize);
    // Every key must fall in exactly one summary's range.
    for k in expected {
        let hits = summaries
            .iter()
            .filter(|s| k >= s.min_key && k <= s.max_key)
            .count();
        assert!(hits >= 1, "key {k} not covered by any BRIN summary");
    }
    // Summaries are monotone increasing — page N's max < page
    // N+1's min.
    for w in summaries.windows(2) {
        assert!(
            w[0].max_key < w[1].min_key,
            "summary ranges overlap: page {} max {} >= page {} min {}",
            w[0].page_index,
            w[0].max_key,
            w[1].page_index,
            w[1].min_key
        );
    }
}

#[test]
fn brin_sidecar_round_trips_through_v2_envelope() {
    let rows = build_rows(150);
    let (v1_bytes, _) = encode_segment(rows.into_iter(), 0.01, SEGMENT_PAGE_BYTES).expect("encode");
    let summaries = derive_brin_summaries(&v1_bytes).expect("derive");
    assert_ne!(summaries.len(), 0);
    let wrapped = wrap_v2_envelope_with_brin(v1_bytes, &summaries, true);
    // Parse it back via OwnedSegment.
    let seg = OwnedSegment::from_bytes(wrapped).expect("v2+brin parses");
    // Lookup still works — the v1 bytes are intact inside.
    assert!(seg.lookup(1).is_some(), "lookup hits a known key");
    assert!(seg.lookup(299).is_some(), "lookup hits another known key");
    // BRIN summaries are recoverable.
    let recovered = seg.brin_summaries();
    assert_eq!(recovered.len(), summaries.len());
    for (a, b) in summaries.iter().zip(recovered) {
        assert_eq!(a, b);
    }
}

#[test]
fn segment_without_brin_sidecar_returns_empty_summaries() {
    let rows = build_rows(50);
    let (v1_bytes, _) = encode_segment(rows.into_iter(), 0.01, SEGMENT_PAGE_BYTES).expect("encode");
    // v1 segment (no v2 wrap).
    let seg1 = OwnedSegment::from_bytes(v1_bytes.clone()).expect("v1 parses");
    assert_eq!(seg1.brin_summaries().len(), 0);
    // v2 envelope without BRIN sidecar.
    let wrapped = wrap_v2_envelope(v1_bytes, true);
    let seg2 = OwnedSegment::from_bytes(wrapped).expect("v2 parses");
    assert_eq!(seg2.brin_summaries().len(), 0);
}

#[test]
fn v2_envelope_round_trips_byte_equal() {
    // Encode v1, wrap into v2 with compression, unwrap, parse.
    // Result must equal the original v1 bytes byte-for-byte.
    let rows = build_rows(1000);
    let (v1_bytes, _) = encode_segment(rows.into_iter(), 0.01, SEGMENT_PAGE_BYTES).expect("encode");
    let wrapped = wrap_v2_envelope(v1_bytes.clone(), true);
    // Compression should produce a smaller envelope on the
    // repetitive segment payload.
    assert!(
        wrapped.len() < v1_bytes.len(),
        "v2 envelope should be smaller: {} vs v1 {}",
        wrapped.len(),
        v1_bytes.len()
    );
    let seg = OwnedSegment::from_bytes(wrapped).expect("v2 unwrap + parse");
    assert_eq!(seg.meta().num_rows, 1000);
    // Lookup still works — the unwrapped bytes match the
    // original v1 segment structure.
    assert!(seg.lookup(1).is_some());
    assert!(seg.lookup(1999).is_some());
}

#[test]
fn v2_envelope_with_compress_false_is_v1_passthrough() {
    let rows = build_rows(64);
    let (v1_bytes, _) = encode_segment(rows.into_iter(), 0.01, SEGMENT_PAGE_BYTES).expect("encode");
    let wrapped = wrap_v2_envelope(v1_bytes.clone(), false);
    assert_eq!(wrapped, v1_bytes);
}

#[test]
fn legacy_v1_segments_still_load_via_from_bytes() {
    // A v7.23 binary must still read v1-magic files written by a
    // pre-v7.23 binary. The encoder emits V5, so the
    // v1 fixture is built by patching the magic back — legal
    // because (a) the CRC footer excludes the magic and (b) a
    // short-row segment's byte layout is identical between v1
    // and V3 (the escape codec only changes payloads >= 64 KiB,
    // and page offsets stay page_size multiples without jumbo
    // pages).
    let rows = build_rows(100);
    let (mut v1_bytes, _) =
        encode_segment(rows.into_iter(), 0.01, SEGMENT_PAGE_BYTES).expect("encode");
    assert_eq!(&v1_bytes[..8], &SEGMENT_MAGIC_V5, "encoder emits V5");
    v1_bytes[..8].copy_from_slice(&SEGMENT_MAGIC);
    // OwnedSegment::from_bytes should handle these unchanged —
    // and report the old string codec.
    let seg = OwnedSegment::from_bytes(v1_bytes).expect("v1 still parses");
    assert_eq!(seg.meta().num_rows, 100);
    assert_eq!(seg.codec_version(), 0, "v1 magic = legacy plain-u16 rules");
}

#[test]
fn v2_envelope_invalid_algo_byte_errors_loudly() {
    // Craft a v2-magic file with an unknown algo byte. Reader
    // must refuse rather than silent-corrupt.
    let mut bogus = Vec::new();
    bogus.extend_from_slice(&SEGMENT_MAGIC_V2);
    bogus.push(0x42); // unknown algo
    bogus.extend_from_slice(&0u32.to_le_bytes());
    let err = OwnedSegment::from_bytes(bogus).unwrap_err();
    assert!(matches!(err, SegmentError::UnknownCompressionAlgo(0x42)));
}

#[test]
fn encode_then_open_roundtrips_meta() {
    let rows = build_rows(1000);
    let (bytes, meta) =
        encode_segment(rows.into_iter(), 0.01, SEGMENT_PAGE_BYTES).expect("encode succeeds");
    let reader = SegmentReader::open(&bytes).expect("open succeeds");
    assert_eq!(reader.meta().num_rows, meta.num_rows);
    assert_eq!(reader.meta().num_pages, meta.num_pages);
    assert_eq!(reader.meta().min_pk, 1);
    assert_eq!(reader.meta().max_pk, 1999);
    assert_eq!(reader.meta().total_bytes, bytes.len());
}

#[test]
fn lookup_finds_every_inserted_key() {
    let rows = build_rows(1000);
    let expected: Vec<_> = rows.clone();
    let (bytes, _) =
        encode_segment(rows.into_iter(), 0.01, SEGMENT_PAGE_BYTES).expect("encode succeeds");
    let reader = SegmentReader::open(&bytes).expect("open succeeds");
    for (key, payload) in expected {
        assert_eq!(
            reader.lookup(key),
            Some(payload),
            "lookup({key}) returned wrong payload"
        );
    }
}

#[test]
fn lookup_returns_none_for_unknown_key() {
    let rows = build_rows(1000);
    let (bytes, _) =
        encode_segment(rows.into_iter(), 0.01, SEGMENT_PAGE_BYTES).expect("encode succeeds");
    let reader = SegmentReader::open(&bytes).expect("open succeeds");
    // Even-numbered keys are gaps in our rows (we used 2i+1).
    for k in (0..2000u64).step_by(2) {
        assert!(reader.lookup(k).is_none(), "expected None for gap key {k}");
    }
    // Out-of-range keys.
    assert!(reader.lookup(99_999).is_none());
    assert!(reader.lookup(0).is_none());
}

#[test]
fn might_contain_short_circuits_out_of_range() {
    let rows = build_rows(100);
    let (bytes, _) = encode_segment(rows.into_iter(), 0.01, SEGMENT_PAGE_BYTES).unwrap();
    let reader = SegmentReader::open(&bytes).unwrap();
    // min_pk=1, max_pk=199. Anything outside MUST be rejected.
    assert!(!reader.might_contain(0));
    assert!(!reader.might_contain(200));
    // Inside range, inserted key MUST pass bloom.
    assert!(reader.might_contain(1));
    assert!(reader.might_contain(199));
}

#[test]
fn scan_yields_rows_in_key_order() {
    let rows = build_rows(500);
    let expected: Vec<_> = rows.clone();
    let (bytes, _) = encode_segment(rows.into_iter(), 0.01, SEGMENT_PAGE_BYTES).unwrap();
    let reader = SegmentReader::open(&bytes).unwrap();
    let scanned: Vec<_> = reader.scan().collect();
    assert_eq!(scanned.len(), 500);
    // Order check.
    for w in scanned.windows(2) {
        assert!(
            w[0].0 < w[1].0,
            "scan out of order: {} >= {}",
            w[0].0,
            w[1].0
        );
    }
    // Content check.
    assert_eq!(scanned, expected);
}

#[test]
fn open_rejects_bad_magic() {
    let rows = build_rows(10);
    let (mut bytes, _) = encode_segment(rows.into_iter(), 0.01, SEGMENT_PAGE_BYTES).unwrap();
    bytes[0] ^= 0xff;
    match SegmentReader::open(&bytes) {
        Err(SegmentError::BadMagic { .. }) => {}
        other => panic!("expected BadMagic, got {other:?}"),
    }
}

#[test]
fn open_rejects_bad_crc() {
    let rows = build_rows(10);
    let (mut bytes, _) = encode_segment(rows.into_iter(), 0.01, SEGMENT_PAGE_BYTES).unwrap();
    // Flip a byte past the header (in the first page payload).
    let off = bytes.len() / 2;
    bytes[off] ^= 0x01;
    match SegmentReader::open(&bytes) {
        Err(SegmentError::BadCrc { .. }) => {}
        other => panic!("expected BadCrc, got {other:?}"),
    }
}

#[test]
fn encode_rejects_unsorted_keys() {
    let rows = vec![(10u64, vec![1]), (5u64, vec![2])];
    match encode_segment(rows.into_iter(), 0.01, SEGMENT_PAGE_BYTES) {
        Err(SegmentError::UnsortedKey { prev: 10, next: 5 }) => {}
        other => panic!("expected UnsortedKey, got {other:?}"),
    }
}

#[test]
fn encode_rejects_empty_input() {
    let rows: Vec<(u64, Vec<u8>)> = vec![];
    match encode_segment(rows.into_iter(), 0.01, SEGMENT_PAGE_BYTES) {
        Err(SegmentError::BadShape(_)) => {}
        other => panic!("expected BadShape for empty input, got {other:?}"),
    }
}

#[test]
fn encode_rejects_bad_page_size() {
    let rows = build_rows(1);
    match encode_segment(rows.clone().into_iter(), 0.01, 128) {
        Err(SegmentError::BadShape(_)) => {}
        other => panic!("expected BadShape for tiny page, got {other:?}"),
    }
    match encode_segment(rows.into_iter(), 0.01, 1_000_000) {
        Err(SegmentError::BadShape(_)) => {}
        other => panic!("expected BadShape for huge page, got {other:?}"),
    }
}

#[test]
fn large_payload_becomes_a_jumbo_page_and_reads_back() {
    // v7.23 (round-14) — a row larger than the page used to be
    // REJECTED, which meant the freezer could never move a big
    // mail body to the cold tier. It now lands in its own
    // unpadded jumbo page; lookup and scan read it back exactly.
    let rows = vec![
        (1u64, vec![0xABu8; 8192]),
        (2u64, vec![7u8; 16]),
        (3u64, vec![0xCDu8; 70_000]),
    ];
    let (bytes, meta) =
        encode_segment(rows.into_iter(), 0.01, SEGMENT_PAGE_BYTES).expect("jumbo encode");
    assert_eq!(meta.num_rows, 3);
    let seg = OwnedSegment::from_bytes(bytes).expect("parses");
    assert_eq!(seg.lookup(1).expect("pk 1").len(), 8192);
    assert_eq!(seg.lookup(2).expect("pk 2").len(), 16);
    let big = seg.lookup(3).expect("pk 3");
    assert_eq!(big.len(), 70_000);
    assert!(big.iter().all(|b| *b == 0xCD));
    // Scan order + payload integrity across the mixed layout.
    let scanned: Vec<(u64, usize)> = seg.scan().map(|(k, p)| (k, p.len())).collect();
    assert_eq!(scanned, vec![(1, 8192), (2, 16), (3, 70_000)]);
}

// --- OwnedSegment (v5.1 catalog cold-tier wrapper) -----------

#[test]
fn owned_segment_lookup_matches_reader_for_every_key() {
    let rows = build_rows(500);
    let expected: Vec<_> = rows.clone();
    let (bytes, _) = encode_segment(rows.into_iter(), 0.01, SEGMENT_PAGE_BYTES).unwrap();
    let bytes_len = bytes.len();
    // Reader sees a borrowed view; collect its outputs before
    // moving the buffer into the owned variant.
    let (r_meta_num_rows, r_meta_min_pk, r_meta_max_pk, r_lookups, r_scan) = {
        let reader = SegmentReader::open(&bytes).unwrap();
        let lookups: Vec<_> = expected.iter().map(|(k, _)| reader.lookup(*k)).collect();
        let scan: Vec<_> = reader.scan().collect();
        (
            reader.meta().num_rows,
            reader.meta().min_pk,
            reader.meta().max_pk,
            lookups,
            scan,
        )
    };
    let owned = OwnedSegment::from_bytes(bytes).unwrap();
    for ((key, expected_payload), reader_payload) in expected.iter().zip(r_lookups.iter()) {
        assert_eq!(reader_payload.as_ref(), Some(expected_payload));
        assert_eq!(owned.lookup(*key).as_ref(), Some(expected_payload));
    }
    // Reader and owned report identical meta + cover identical scan output.
    assert_eq!(r_meta_num_rows, owned.meta().num_rows);
    assert_eq!(r_meta_min_pk, owned.meta().min_pk);
    assert_eq!(r_meta_max_pk, owned.meta().max_pk);
    let o_scan: Vec<_> = owned.scan().collect();
    assert_eq!(r_scan, o_scan);
    assert_eq!(owned.bytes().len(), bytes_len);
}

#[test]
fn owned_segment_might_contain_matches_reader() {
    let rows = build_rows(64);
    let (bytes, _) = encode_segment(rows.into_iter(), 0.01, SEGMENT_PAGE_BYTES).unwrap();
    let probes = [0u64, 1, 50, 127, 128, 200];
    let reader_results: Vec<bool> = {
        let reader = SegmentReader::open(&bytes).unwrap();
        probes.iter().map(|k| reader.might_contain(*k)).collect()
    };
    let owned = OwnedSegment::from_bytes(bytes).unwrap();
    for (key, r_hit) in probes.iter().zip(reader_results.iter()) {
        assert_eq!(*r_hit, owned.might_contain(*key));
    }
}

#[test]
fn owned_segment_rejects_bad_bytes_at_construction() {
    // Construct + flip header byte → from_bytes should refuse.
    let rows = build_rows(8);
    let (mut bytes, _) = encode_segment(rows.into_iter(), 0.01, SEGMENT_PAGE_BYTES).unwrap();
    bytes[0] ^= 0xff; // smash magic
    match OwnedSegment::from_bytes(bytes) {
        Err(SegmentError::BadMagic { .. }) => {}
        other => panic!("expected BadMagic, got {other:?}"),
    }
}

#[test]
fn owned_segment_lookup_returns_none_for_missing_key() {
    let rows = build_rows(100); // keys = 2i+1 → 1..199
    let (bytes, _) = encode_segment(rows.into_iter(), 0.01, SEGMENT_PAGE_BYTES).unwrap();
    let owned = OwnedSegment::from_bytes(bytes).unwrap();
    // Gap (even) keys + out-of-range keys.
    for key in [0u64, 2, 50, 198, 200, 9999] {
        assert!(
            owned.lookup(key).is_none(),
            "expected None for non-inserted key {key}, got Some"
        );
    }
}
