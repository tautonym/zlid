use std::cell::Cell;
use std::rc::Rc;

use super::{fill_system_random, random_value, EntropySource};
use crate::profile::max_value_for_bits;
use crate::Error;

struct RecordingEntropy {
    requested: Rc<Cell<usize>>,
    byte: u8,
}

impl EntropySource for RecordingEntropy {
    fn fill_bytes(&mut self, out: &mut [u8]) -> crate::Result<()> {
        self.requested.set(out.len());
        out.fill(self.byte);
        Ok(())
    }
}

#[test]
fn ordered_profiles_request_only_their_seven_entropy_bytes() {
    for (bits, expected) in [(52, 0x000A_AAAA_AAAA_AAAA), (56, 0x00AA_AAAA_AAAA_AAAA)] {
        let requested = Rc::new(Cell::new(usize::MAX));
        let mut entropy = RecordingEntropy {
            requested: Rc::clone(&requested),
            byte: 0xaa,
        };

        assert_eq!(random_value(&mut entropy, bits).unwrap(), expected);
        assert_eq!(requested.get(), 7);
    }
}

#[test]
fn stack_buffer_preserves_big_endian_masking_for_every_width() {
    for bits in 1..=64 {
        let requested = Rc::new(Cell::new(usize::MAX));
        let mut entropy = RecordingEntropy {
            requested: Rc::clone(&requested),
            byte: 0xff,
        };
        let expected = if bits == 64 {
            u64::MAX
        } else {
            (1u64 << bits) - 1
        };

        assert_eq!(random_value(&mut entropy, bits).unwrap(), expected);
        assert_eq!(requested.get(), usize::from(bits.div_ceil(8)));
    }
}

#[test]
fn payload_mask_supports_zero_through_full_word_width() {
    assert_eq!(max_value_for_bits(0), 0);
    for bits in 1..=64 {
        assert_eq!(max_value_for_bits(bits), u64::MAX >> (64 - bits));
    }
}

#[test]
fn system_entropy_adapter_preserves_backend_output_and_errors() {
    let mut out = [0; 3];
    fill_system_random(&mut out, |bytes| {
        bytes.copy_from_slice(&[0x4a, 0xa1, 0x62]);
        Ok(())
    })
    .unwrap();
    assert_eq!(out, [0x4a, 0xa1, 0x62]);

    let error = getrandom::Error::UNEXPECTED;
    let result = fill_system_random(&mut out, |bytes| {
        bytes[0] = 0xff;
        Err(error)
    });
    assert_eq!(result, Err(Error::EntropyUnavailable(error.to_string())));
}

#[test]
fn closure_entropy_can_retry_after_a_short_output() {
    let mut responses = [vec![0xff], vec![0x4a, 0xa1, 0x62]].into_iter();
    let mut entropy = |requested| {
        assert_eq!(requested, 3);
        responses.next().expect("scripted entropy response")
    };
    let mut out = [0xa5; 3];

    assert_eq!(
        entropy.fill_bytes(&mut out),
        Err(Error::InvalidLength {
            what: "random source output",
            expected: 3,
            actual: 1,
        })
    );
    assert_eq!(out, [0xa5; 3]);
    entropy.fill_bytes(&mut out).unwrap();
    assert_eq!(out, [0x4a, 0xa1, 0x62]);
}
