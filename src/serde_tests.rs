use std::io::ErrorKind;

use serde::de::value::{Error, SeqDeserializer};
use serde::de::{Deserializer, Visitor};

use super::{deserialize_with_mode, serialize_binary, serialize_with_mode, BinaryVisitor};
use crate::ZLID;

#[test]
fn serde_dispatch_preserves_both_wire_representations() -> Result<(), String> {
    // Text and bytes from vector O1 in conformance/zlid-v0.1-golden.json.
    let id =
        ZLID::parse_canonical("01K2R7KFWE5807000000000001").map_err(|error| error.to_string())?;
    // Drive both adapter modes through the same reader and writer types.
    for (human_readable, expected) in [
        (true, "\"01K2R7KFWE5807000000000001\""),
        (false, "[1,152,176,121,191,142,42,0,112,0,0,0,0,0,0,1]"),
    ] {
        let mut output = Vec::new();
        let mut serializer = serde_json::Serializer::new(&mut output);
        serialize_with_mode(&id, &mut serializer, human_readable)
            .map_err(|error| error.to_string())?;
        if output != expected.as_bytes() {
            return Err("serializer chose the wrong wire representation".to_string());
        }

        let mut deserializer = serde_json::Deserializer::from_str(expected);
        let decoded = deserialize_with_mode(&mut deserializer, human_readable)
            .map_err(|error| error.to_string())?;
        deserializer.end().map_err(|error| error.to_string())?;
        if decoded != id {
            return Err("deserializer changed the ID".to_string());
        }
    }
    Ok(())
}

#[test]
fn binary_visitor_accepts_exactly_sixteen_tuple_elements() -> Result<(), String> {
    let bytes = [0x5a; ZLID::BYTE_LENGTH];
    let actual = visit(&bytes).map_err(|error| error.to_string())?;
    if actual.bytes() != bytes {
        return Err("binary visitor changed tuple bytes".to_string());
    }
    Ok(())
}

#[test]
fn binary_visitor_rejects_short_and_long_tuples() -> Result<(), String> {
    let short = [0u8; ZLID::BYTE_LENGTH - 1];
    let short_error = visit(&short)
        .err()
        .ok_or_else(|| "binary visitor accepted a short tuple".to_string())?
        .to_string();
    if !short_error.contains("invalid length 15") {
        return Err(short_error);
    }

    let long = [0u8; ZLID::BYTE_LENGTH + 1];
    let long_error = visit(&long)
        .err()
        .ok_or_else(|| "binary visitor accepted a long tuple".to_string())?
        .to_string();
    if !long_error.contains("invalid length 17") {
        return Err(long_error);
    }
    Ok(())
}

#[test]
fn binary_visitor_propagates_invalid_byte_errors() -> Result<(), String> {
    let bytes = ["0"; ZLID::BYTE_LENGTH - 1].join(",");
    let input = ["[", bytes.as_str(), ",256]"].concat();
    let error = visit_json_tuple(&input)
        .err()
        .ok_or_else(|| "binary visitor accepted a byte outside 0..=255".to_string())?;
    if !error.is_data() || !error.to_string().contains("expected u8") {
        return Err(error.to_string());
    }
    Ok(())
}

#[test]
fn binary_visitor_propagates_errors_when_checking_for_extra_elements() -> Result<(), String> {
    let bytes = ["0"; ZLID::BYTE_LENGTH].join(",");
    let input = ["[", bytes.as_str(), ",?]"].concat();
    let error = visit_json_tuple(&input)
        .err()
        .ok_or_else(|| "binary visitor accepted a malformed trailing element".to_string())?;
    if !error.is_syntax() || error.column() != input.len() - 1 {
        return Err(error.to_string());
    }
    Ok(())
}

#[test]
fn binary_visitor_rejects_an_extra_structured_element() -> Result<(), String> {
    let bytes = ["0"; ZLID::BYTE_LENGTH].join(",");
    let exact = ["[", bytes.as_str(), "]"].concat();
    let value = visit_json_tuple(&exact).map_err(|error| error.to_string())?;
    if value != ZLID::NIL {
        return Err("binary visitor changed the zero tuple".to_string());
    }

    let oversized = ["[", bytes.as_str(), ",[]]"].concat();
    let error = visit_json_tuple(&oversized)
        .err()
        .ok_or_else(|| "binary visitor accepted an extra structured element".to_string())?;
    if !error.is_data() || !error.to_string().contains("invalid length 17") {
        return Err(error.to_string());
    }
    Ok(())
}

#[test]
fn binary_serializer_propagates_tuple_boundary_write_failures() -> Result<(), String> {
    let bytes = ["0"; ZLID::BYTE_LENGTH].join(",");
    let tuple = ["[", bytes.as_str(), "]"].concat();
    let mut buffer = [0; ZLID::BYTE_LENGTH * 2 + 1];
    for capacity in [0, tuple.len() - 1] {
        let mut serializer = serde_json::Serializer::new(&mut buffer[..capacity]);
        let error = serialize_binary(&ZLID::NIL, &mut serializer)
            .err()
            .ok_or_else(|| "binary serializer accepted an undersized tuple buffer".to_string())?;
        if error.io_error_kind() != Some(ErrorKind::WriteZero) {
            return Err(error.to_string());
        }
        if buffer[..capacity] != tuple.as_bytes()[..capacity] {
            return Err("binary serializer stopped before the tuple boundary".to_string());
        }
    }
    Ok(())
}

fn visit_json_tuple(input: &str) -> Result<ZLID, serde_json::Error> {
    serde_json::Deserializer::from_str(input).deserialize_tuple(ZLID::BYTE_LENGTH, BinaryVisitor)
}

fn visit(bytes: &[u8]) -> Result<ZLID, Error> {
    let sequence = SeqDeserializer::<_, Error>::new(bytes.iter().copied());
    BinaryVisitor.visit_seq(sequence)
}
