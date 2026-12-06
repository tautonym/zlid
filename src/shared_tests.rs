use std::sync::mpsc::{self, Sender};
use std::sync::Arc;
use std::time::Duration;

use super::SharedOrderedGenerator;
use crate::constants::MAX_TS;
use crate::ordered::OrderedGeneratorCore;
use crate::wire::unpack_ordered;
use crate::{EntropySource, Error, Inspection, Profile};

struct SignalingEntropy {
    signal: Sender<usize>,
    fail: bool,
}

impl EntropySource for SignalingEntropy {
    fn fill_bytes(&mut self, out: &mut [u8]) -> crate::Result<()> {
        self.signal.send(out.len()).expect("signal receiver");
        if self.fail {
            return Err(Error::EntropyUnavailable(
                "injected entropy failure".to_string(),
            ));
        }
        out.fill(0);
        Ok(())
    }
}

struct ScriptedEntropy {
    chunks: [[u8; 7]; 2],
    calls: usize,
}

impl EntropySource for ScriptedEntropy {
    fn fill_bytes(&mut self, out: &mut [u8]) -> crate::Result<()> {
        out.copy_from_slice(&self.chunks[self.calls]);
        self.calls += 1;
        Ok(())
    }
}

#[test]
fn shared_generation_preserves_each_entropy_draw() -> crate::Result<()> {
    let generator = SharedOrderedGenerator::new();
    let mut entropy = ScriptedEntropy {
        chunks: [
            [0x12, 0x34, 0x56, 0x78, 0x9a, 0xbc, 0xde],
            [0xf1, 0xe2, 0xd3, 0xc4, 0xb5, 0xa6, 0x97],
        ],
        calls: 0,
    };

    for expected_tail in [0x0012_3456_789a_bcde, 0x00f1_e2d3_c4b5_a697] {
        let id = generator.next_with_entropy(17, &mut entropy)?;
        assert_eq!(unpack_ordered(id.as_bytes())?.random_tail, expected_tail);
    }
    assert_eq!(entropy.calls, 2);
    Ok(())
}

#[test]
fn entropy_is_drawn_before_the_shared_state_lock() {
    let generator = Arc::new(SharedOrderedGenerator::new());
    let guard = generator.0.lock().expect("shared state lock");
    let (entropy_tx, entropy_rx) = mpsc::channel();
    let (result_tx, result_rx) = mpsc::channel();
    let thread_generator = Arc::clone(&generator);

    let handle = std::thread::spawn(move || {
        let mut entropy = SignalingEntropy {
            signal: entropy_tx,
            fail: false,
        };
        result_tx
            .send(thread_generator.next_with_entropy(17, &mut entropy))
            .expect("result receiver");
    });

    assert_eq!(entropy_rx.recv_timeout(Duration::from_secs(1)).unwrap(), 7);
    assert!(result_rx.try_recv().is_err());
    drop(guard);

    let id = result_rx
        .recv_timeout(Duration::from_secs(1))
        .unwrap()
        .unwrap();
    handle.join().expect("generation thread");
    let Inspection::Ordered { partition, .. } = id.inspect() else {
        panic!("shared generator returned a non-ordered ID");
    };
    assert_eq!(partition, 17);
}

#[test]
fn entropy_failure_neither_waits_for_the_lock_nor_initializes_state() {
    let generator = Arc::new(SharedOrderedGenerator::new());
    let guard = generator.0.lock().expect("shared state lock");
    let (entropy_tx, entropy_rx) = mpsc::channel();
    let (result_tx, result_rx) = mpsc::channel();
    let thread_generator = Arc::clone(&generator);

    let handle = std::thread::spawn(move || {
        let mut entropy = SignalingEntropy {
            signal: entropy_tx,
            fail: true,
        };
        result_tx
            .send(thread_generator.next_with_entropy(29, &mut entropy))
            .expect("result receiver");
    });

    assert_eq!(entropy_rx.recv_timeout(Duration::from_secs(1)).unwrap(), 7);
    assert!(matches!(
        result_rx.recv_timeout(Duration::from_secs(1)).unwrap(),
        Err(Error::EntropyUnavailable(_))
    ));
    drop(guard);
    handle.join().expect("generation thread");

    let (signal, _receiver) = mpsc::channel();
    let mut entropy = SignalingEntropy {
        signal,
        fail: false,
    };
    let id = generator.next_with_entropy(29, &mut entropy).unwrap();
    let Inspection::Ordered {
        partition,
        sequence,
        ..
    } = id.inspect()
    else {
        panic!("shared generator returned a non-ordered ID");
    };
    assert_eq!((partition, sequence), (29, 0));
}

#[test]
fn invalid_predrawn_tail_does_not_initialize_stream() {
    let generator = SharedOrderedGenerator::new();
    let mut core = generator.0.lock().expect("shared state lock");

    assert!(matches!(
        core.next_with_random_tail(Some(43), u64::MAX),
        Err(Error::FieldOutOfRange { .. })
    ));
    let id = core.next_with_random_tail(Some(43), 0).unwrap();
    let Inspection::Ordered {
        partition,
        sequence,
        ..
    } = id.inspect()
    else {
        panic!("shared core returned a non-ordered ID");
    };
    assert_eq!((partition, sequence), (43, 0));
}

#[test]
fn invalid_clock_with_predrawn_tail_does_not_initialize_stream() -> crate::Result<()> {
    let mut times = [MAX_TS + 1, 0, 0].into_iter();
    let mut core = OrderedGeneratorCore::new(Profile::Default, 43, move || {
        times.next().expect("clock sample")
    });

    assert!(matches!(
        core.next_with_random_tail(None, 0x1234),
        Err(Error::Clock(_))
    ));
    for (sequence, tail) in [(0, 0x5678), (1, 0x9abc)] {
        let id = core.next_with_random_tail(None, tail)?;
        let fields = unpack_ordered(id.as_bytes())?;
        assert_eq!(
            (
                fields.timestamp_ms,
                fields.partition,
                fields.sequence,
                fields.random_tail
            ),
            (0, 43, sequence, tail)
        );
    }
    Ok(())
}

#[test]
fn shared_generation_reports_a_poisoned_state_lock() {
    let generator = SharedOrderedGenerator::new();
    let result = std::panic::catch_unwind(|| {
        let _guard = generator.0.lock().expect("unpoisoned state lock");
        panic!("poison the shared state lock");
    });
    assert!(result.is_err());

    let mut entropy = ScriptedEntropy {
        chunks: [[0xa5; 7]; 2],
        calls: 0,
    };
    assert_eq!(
        generator.next_with_entropy(17, &mut entropy),
        Err(Error::GeneratorPoisoned)
    );
    assert_eq!(entropy.calls, 1);
}
