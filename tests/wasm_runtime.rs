//! Runtime qualification for the JavaScript clock and entropy adapters.

#![cfg(all(target_arch = "wasm32", target_os = "unknown"))]

use std::collections::BTreeSet;

use wasm_bindgen_test::wasm_bindgen_test;
use zlid::{Family, InspectionKind, ZLID};

#[wasm_bindgen_test]
fn javascript_clock_and_entropy_support_public_generation() -> zlid::Result<()> {
    assert_eq!(ZLID::next()?.inspect().kind(), InspectionKind::Ordered);
    let mut seen = BTreeSet::new();
    for _ in 0..64 {
        let id = ZLID::random()?;
        assert_eq!(id.family(), Some(Family::Random));
        assert_eq!(ZLID::parse_canonical(&id.text())?, id);
        assert_eq!(ZLID::from_bytes(id.as_bytes())?, id);
        assert!(
            seen.insert(id.bytes()),
            "system entropy produced a duplicate ID"
        );
    }
    Ok(())
}
