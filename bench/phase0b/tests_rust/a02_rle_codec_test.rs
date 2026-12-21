use solution::*;

#[test]
fn test_rle_encode_decode_roundtrip_and_empty() {
    let empty: [u8; 0] = [];
    let enc_empty = rle_encode(&empty);
    assert!(enc_empty.is_empty());
    assert_eq!(rle_decode(&enc_empty), Ok(Vec::new()));

    let raw = [65u8, 65, 65, 66, 67, 67, 65];
    let runs = rle_encode(&raw);
    assert_eq!(
        runs,
        vec![
            RleRun { byte: 65, count: 3 },
            RleRun { byte: 66, count: 1 },
            RleRun { byte: 67, count: 2 },
            RleRun { byte: 65, count: 1 },
        ]
    );
    assert_eq!(rle_decode(&runs), Ok(raw.to_vec()));
}

#[test]
fn test_rle_decode_rejects_zero_count() {
    let bad = [
        RleRun { byte: 10, count: 2 },
        RleRun { byte: 20, count: 0 },
    ];
    assert_eq!(rle_decode(&bad), Err(RleErr::ZeroCount));
}
