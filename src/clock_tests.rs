use super::checked_millis;
use crate::constants::MAX_TS;
use crate::Error;

#[test]
fn validates_the_complete_wire_timestamp_range() {
    assert_eq!(checked_millis(0).unwrap(), 0);
    assert_eq!(checked_millis(u128::from(MAX_TS)).unwrap(), MAX_TS);
    assert!(matches!(
        checked_millis(u128::from(MAX_TS) + 1),
        Err(Error::Clock(_))
    ));
}

#[cfg(not(all(target_arch = "wasm32", target_os = "unknown", feature = "wasm-js")))]
#[test]
fn system_time_rejects_pre_epoch_and_truncates_to_milliseconds() {
    use std::time::{Duration, UNIX_EPOCH};

    assert_eq!(super::SystemClock::millis_at(UNIX_EPOCH).unwrap(), 0);
    assert_eq!(
        super::SystemClock::millis_at(UNIX_EPOCH + Duration::from_micros(1_999)).unwrap(),
        1
    );
    assert_eq!(
        super::SystemClock::millis_at(UNIX_EPOCH - Duration::from_micros(1)),
        Err(Error::Clock(
            "system clock is before the Unix epoch".to_string()
        ))
    );
}
