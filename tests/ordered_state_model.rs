//! Mixed generator histories checked against a logical-position model.

use std::cell::Cell;
use std::rc::Rc;

use zlid::{
    advanced::{Clock, EntropySource},
    wire::unpack_ordered,
    Error, OrderedGenerator, Profile,
};

const MAX_TIMESTAMP: u64 = (1 << 48) - 1;
const PRIMARY_PARTITION: u8 = 0xa5;

#[derive(Clone, Copy)]
struct Layout {
    profile: Profile,
    slots_per_ms: u64,
    entropy_bits: u32,
    normal_tag: u8,
    clamped_tag: u8,
}

const LAYOUTS: [Layout; 2] = [
    Layout {
        profile: Profile::Default,
        slots_per_ms: 1 << 12,
        entropy_bits: 56,
        normal_tag: 1,
        clamped_tag: 3,
    },
    Layout {
        profile: Profile::HighThroughput,
        slots_per_ms: 1 << 16,
        entropy_bits: 52,
        normal_tag: 2,
        clamped_tag: 4,
    },
];

#[derive(Clone, Copy, Debug, Default)]
struct Attempt {
    partition: u8,
    timestamp_ms: Option<u64>,
    entropy_word: u64,
    entropy_fails: bool,
}

#[derive(Default)]
struct InputState {
    attempt: Cell<Attempt>,
    clock_reads: Cell<u8>,
    entropy_draws: Cell<u8>,
}

#[derive(Clone, Default)]
struct ScriptedInputs(Rc<InputState>);

impl Clock for ScriptedInputs {
    fn now_ms(&mut self) -> zlid::Result<u64> {
        self.0.clock_reads.set(self.0.clock_reads.get() + 1);
        self.0
            .attempt
            .get()
            .timestamp_ms
            .ok_or_else(|| Error::Clock("scripted clock failure".into()))
    }
}

impl EntropySource for ScriptedInputs {
    fn fill_bytes(&mut self, out: &mut [u8]) -> zlid::Result<()> {
        self.0.entropy_draws.set(self.0.entropy_draws.get() + 1);
        let attempt = self.0.attempt.get();
        let bytes = attempt.entropy_word.to_be_bytes();
        if attempt.entropy_fails {
            out[..3].copy_from_slice(&bytes[1..4]);
            return Err(Error::EntropyUnavailable("scripted partial write".into()));
        }
        out.copy_from_slice(&bytes[1..]);
        Ok(())
    }
}

enum ModelError {
    ClockRead,
    TimestampRange,
    Entropy,
}

fn advance_model(
    layout: Layout,
    positions: &mut [Option<u128>; 256],
    attempt: Attempt,
) -> Result<(u64, u32, u8), ModelError> {
    let observed_ms = u128::from(attempt.timestamp_ms.ok_or(ModelError::ClockRead)?);
    let capacity = u128::from(layout.slots_per_ms);
    let previous = &mut positions[usize::from(attempt.partition)];

    // Choose the earliest position at or after the observed time and strictly
    // after the last committed position. Division then yields the logical time
    // and sequence regardless of how many times the sequence has carried.
    let minimum = observed_ms * capacity;
    let position = previous.map_or(minimum, |last| minimum.max(last + 1));
    let logical_ms = position / capacity;
    if logical_ms > u128::from(MAX_TIMESTAMP) {
        return Err(ModelError::TimestampRange);
    }
    if attempt.entropy_fails {
        return Err(ModelError::Entropy);
    }

    let tag = if previous.is_some_and(|last| last / capacity > observed_ms) {
        layout.clamped_tag
    } else {
        layout.normal_tag
    };
    *previous = Some(position);
    Ok((logical_ms as u64, (position % capacity) as u32, tag))
}

#[test]
fn mixed_generation_histories_match_logical_positions() {
    for layout in LAYOUTS {
        let inputs = ScriptedInputs::default();
        let mut generator = OrderedGenerator::with_sources(
            layout.profile,
            PRIMARY_PARTITION,
            inputs.clone(),
            inputs.clone(),
        );
        let mut positions = [None; 256];
        let mut entropy_word = 0x0123_4567_89ab_cdefu64;
        let mut check = |partition, timestamp_ms, entropy_fails| {
            entropy_word = entropy_word.wrapping_add(0x9e37_79b9_7f4a_7c15);
            let attempt = Attempt {
                partition,
                timestamp_ms,
                entropy_word,
                entropy_fails,
            };
            inputs.0.attempt.set(attempt);
            let expected = advance_model(layout, &mut positions, attempt);
            let actual = if partition == PRIMARY_PARTITION {
                generator.next()
            } else {
                generator.next_with_partition(partition)
            };
            assert_eq!(inputs.0.clock_reads.replace(0), 1, "{attempt:?}");
            let expected_draws = u8::from(matches!(expected, Ok(_) | Err(ModelError::Entropy)));
            assert_eq!(
                inputs.0.entropy_draws.replace(0),
                expected_draws,
                "{attempt:?}"
            );
            match expected {
                Ok((timestamp_ms, sequence, tag)) => {
                    let id = actual.unwrap_or_else(|error| panic!("{attempt:?}: {error}"));
                    let fields = unpack_ordered(id.as_bytes()).expect("ordered payload");
                    let random_tail = entropy_word & ((1 << layout.entropy_bits) - 1);
                    assert_eq!(
                        (
                            fields.profile,
                            fields.timestamp_ms,
                            fields.partition,
                            fields.sequence,
                            fields.random_tail,
                            fields.tag,
                        ),
                        (
                            layout.profile,
                            timestamp_ms,
                            partition,
                            sequence,
                            random_tail,
                            tag
                        ),
                        "{attempt:?}"
                    );
                }
                Err(ModelError::ClockRead) => assert_eq!(
                    actual,
                    Err(Error::Clock("scripted clock failure".into())),
                    "{attempt:?}"
                ),
                Err(ModelError::TimestampRange) => {
                    assert!(
                        matches!(actual, Err(Error::Clock(_))),
                        "{attempt:?}: {actual:?}"
                    );
                }
                Err(ModelError::Entropy) => assert_eq!(
                    actual,
                    Err(Error::EntropyUnavailable("scripted partial write".into())),
                    "{attempt:?}"
                ),
            }
        };
        check_history(layout.slots_per_ms, &mut check);
    }
}

fn check_history(slots_per_ms: u64, check: &mut impl FnMut(u8, Option<u64>, bool)) {
    let clock_readings = [
        Some(0),
        Some(0),
        Some(4),
        Some(2),
        None,
        Some(2),
        Some(4),
        Some(5),
        Some(MAX_TIMESTAMP + 1),
        Some(3),
        Some(19),
    ];
    for (round, timestamp_ms) in clock_readings.into_iter().enumerate() {
        for index in 0..=u8::MAX {
            let partition = index.wrapping_mul(17).wrapping_add(round as u8);
            let entropy_fails = (usize::from(partition) + round).is_multiple_of(19);
            check(partition, timestamp_ms, entropy_fails);
        }
    }

    // Exhaust the sequence, retry a failed carry, then catch up with the clock.
    for index in 0..slots_per_ms {
        if index.is_multiple_of(4096) {
            check(u8::MAX, Some(1_001), false);
        }
        check(PRIMARY_PARTITION, Some(1_000), false);
    }
    check(PRIMARY_PARTITION, Some(999), true);
    check(u8::MAX, None, false);
    for timestamp_ms in [999, 1_000, 1_001, 1_002] {
        check(PRIMARY_PARTITION, Some(timestamp_ms), false);
    }

    // Exhaust the final millisecond without disrupting a different partition.
    for _ in 0..slots_per_ms {
        check(PRIMARY_PARTITION, Some(MAX_TIMESTAMP), false);
    }
    check(PRIMARY_PARTITION, Some(MAX_TIMESTAMP), false);
    check(PRIMARY_PARTITION, Some(0), false);
    check(PRIMARY_PARTITION, Some(u64::MAX), false);
    check(u8::MAX, Some(MAX_TIMESTAMP), false);
    check(PRIMARY_PARTITION, Some(MAX_TIMESTAMP), false);
}
