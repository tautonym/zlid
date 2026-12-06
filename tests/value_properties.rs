//! Deterministic whole-value, inspection, entropy, and concurrency properties.

use std::collections::HashSet;
use std::sync::{Arc, Barrier};

use zlid::{
    advanced::EntropySource, Error, Family, Inspection, InspectionKind, SentinelName, ZLID,
};

const ALPHABET: &[u8] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";

#[test]
fn arbitrary_payloads_round_trip_and_inspect_consistently() {
    let mut values = deterministic_values();
    values.push(ZLID::NIL);
    values.push(ZLID::MAX);

    for value in &values {
        let bytes = value.bytes();
        let text = value.text();
        let hex = value.bytes_hex();
        let inspection = value.inspect();

        assert_eq!(value.as_bytes(), &bytes);
        assert_eq!(ZLID::from_bytes(&bytes).unwrap(), *value);
        assert_eq!(ZLID::parse(&text).unwrap(), *value);
        assert_eq!(text.len(), 26);
        assert!(text.bytes().all(|byte| ALPHABET.contains(&byte)));
        assert_eq!(inspection.text(), text);
        assert_eq!(inspection.bytes_hex(), hex);
        assert_eq!(inspection.tag(), value.tag());
        assert_inspection_classification(*value, &inspection);
    }

    let mut by_bytes = values.clone();
    by_bytes.sort();
    let byte_order_text: Vec<_> = by_bytes.iter().map(ZLID::text).collect();
    let mut text_order = byte_order_text.clone();
    text_order.sort();
    assert_eq!(byte_order_text, text_order);
    for pair in by_bytes.windows(2) {
        assert_eq!(pair[0].cmp(&pair[1]), pair[0].bytes().cmp(&pair[1].bytes()));
    }
}

#[test]
fn random_generation_preserves_every_payload_bit() {
    fn assert_payload(input: [u8; ZLID::BYTE_LENGTH]) {
        const LAST_BYTE: usize = ZLID::BYTE_LENGTH - 1;
        let mut source = |requested: usize| {
            assert_eq!(requested, input.len());
            input.to_vec()
        };
        let mut expected = input;
        expected[LAST_BYTE] = (expected[LAST_BYTE] & 0xf0) | 5;

        let id = ZLID::random_with(&mut source).unwrap();
        assert_eq!(id.family(), Some(Family::Random));
        assert_eq!(id.bytes(), expected, "input entropy {input:02x?}");
    }

    assert_payload([
        0x12, 0x34, 0x56, 0x78, 0x9a, 0xbc, 0xde, 0xf0, 0x0f, 0xed, 0xcb, 0xa9, 0x87, 0x65, 0x43,
        0x21,
    ]);
    for bit in 0..ZLID::BYTE_LENGTH * 8 {
        let mut input = [0; ZLID::BYTE_LENGTH];
        input[bit / 8] = 1 << (bit % 8);
        assert_payload(input);
    }
}

#[test]
fn random_generation_propagates_entropy_failure_after_a_partial_write() {
    struct PartialWrite;

    impl EntropySource for PartialWrite {
        fn fill_bytes(&mut self, out: &mut [u8]) -> zlid::Result<()> {
            assert_eq!(out.len(), ZLID::BYTE_LENGTH);
            out[..8].fill(0xa5);
            Err(Error::EntropyUnavailable("partial entropy failure".into()))
        }
    }

    assert_eq!(
        ZLID::random_with(&mut PartialWrite),
        Err(Error::EntropyUnavailable("partial entropy failure".into()))
    );
}

#[test]
fn random_generation_rejects_every_wrong_output_length() {
    for actual in [0, 1, 15, 17, 32] {
        let mut source = |requested: usize| {
            assert_eq!(requested, 16);
            vec![0; actual]
        };
        assert!(matches!(
            ZLID::random_with(&mut source),
            Err(Error::InvalidLength {
                what: "random source output",
                expected: 16,
                actual: observed,
            }) if observed == actual
        ));
    }
}

#[test]
fn shared_generator_is_unique_and_partition_correct_across_threads() -> zlid::Result<()> {
    const THREADS: usize = 8;
    const IDS_PER_THREAD: usize = 64;
    const PARTITION: u8 = 73;
    let barrier = Arc::new(Barrier::new(THREADS));
    let mut handles = Vec::new();

    for _ in 0..THREADS {
        let barrier = Arc::clone(&barrier);
        handles.push(std::thread::spawn(move || -> zlid::Result<_> {
            barrier.wait();
            let mut ids = Vec::with_capacity(IDS_PER_THREAD);
            for _ in 0..IDS_PER_THREAD {
                ids.push(ZLID::next_with_partition(PARTITION)?);
            }
            Ok(ids)
        }));
    }

    let mut unique = HashSet::with_capacity(THREADS * IDS_PER_THREAD);
    for handle in handles {
        let ids = handle.join().expect("generator thread panicked")?;
        for id in ids {
            let Inspection::Ordered {
                partition: actual, ..
            } = id.inspect()
            else {
                panic!("shared generator emitted a non-ordered value");
            };
            assert_eq!(actual, PARTITION);
            assert!(unique.insert(id), "shared generator emitted a duplicate");
        }
    }
    assert_eq!(unique.len(), THREADS * IDS_PER_THREAD);
    Ok(())
}

fn deterministic_values() -> Vec<ZLID> {
    let mut state = 0xA076_1D64_78BD_642Fu64;
    let mut values = Vec::with_capacity(2_064);
    for _ in 0..2_048 {
        let mut bytes = [0; 16];
        for chunk in bytes.as_chunks_mut::<8>().0 {
            state = next_value(state);
            chunk.copy_from_slice(&state.to_be_bytes());
        }
        values.push(ZLID::from_array(bytes));
    }
    for tag in 0..=15u8 {
        let mut bytes = [0xA5; 16];
        bytes[15] = (bytes[15] & 0xF0) | tag;
        values.push(ZLID::from_array(bytes));
    }
    values
}

fn assert_inspection_classification(value: ZLID, inspection: &Inspection) {
    let (kind, family, kind_name, sentinel, known) = if value == ZLID::NIL || value == ZLID::MAX {
        (InspectionKind::Sentinel, None, "sentinel", true, false)
    } else {
        match value.tag() {
            1..=4 => (
                InspectionKind::Ordered,
                Some(Family::Ordered),
                "ordered",
                false,
                true,
            ),
            5 => (
                InspectionKind::Random,
                Some(Family::Random),
                "random",
                false,
                true,
            ),
            6..=9 => (
                InspectionKind::Alias,
                Some(Family::Alias),
                "alias",
                false,
                true,
            ),
            _ => (InspectionKind::Opaque, None, "opaque", false, false),
        }
    };
    assert_eq!(value.kind(), kind);
    assert_eq!(value.family(), family);
    assert_eq!(inspection.kind(), kind);
    assert_eq!(inspection.family(), family);
    assert_eq!(inspection.is_sentinel(), sentinel);
    assert_eq!(inspection.is_known_family(), known);
    assert_eq!(kind.wire_name(), kind_name);
    match inspection {
        Inspection::Sentinel {
            name: SentinelName::Nil,
            ..
        } => assert_eq!(SentinelName::Nil.wire_name(), "NIL"),
        Inspection::Sentinel {
            name: SentinelName::Max,
            ..
        } => assert_eq!(SentinelName::Max.wire_name(), "MAX"),
        _ => {}
    }
}

fn next_value(mut value: u64) -> u64 {
    value ^= value >> 12;
    value ^= value << 25;
    value ^= value >> 27;
    value.wrapping_mul(0x2545_F491_4F6C_DD1D)
}
