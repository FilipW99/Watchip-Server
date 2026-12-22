//! The Cast wire format. Each message is a protobuf `CastMessage` sent with
//! its length in front, as a 32-bit big-endian number:
//!
//! ```text
//! message CastMessage {
//!   required ProtocolVersion protocol_version = 1;  // CASTV2_1_0 = 0
//!   required string source_id = 2;
//!   required string destination_id = 3;
//!   required string namespace = 4;
//!   required PayloadType payload_type = 5;          // STRING = 0, BINARY = 1
//!   optional string payload_utf8 = 6;
//!   optional bytes payload_binary = 7;
//! }
//! ```
//!
//! Only these seven fields exist in practice, so the encoding is written
//! out here rather than generated.

/// Cast devices refuse messages over 64 KiB.
pub const MAX_MESSAGE_BYTES: usize = 64 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CastMessage {
    pub source: String,
    pub destination: String,
    pub namespace: String,
    pub payload: Payload,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Payload {
    /// JSON, for every namespace Watchip uses.
    Text(String),
    /// Device authentication uses binary payloads; Watchip ignores them.
    Binary(Vec<u8>),
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum DecodeError {
    #[error("the message ends in the middle of a field")]
    Truncated,
    #[error("unsupported protobuf wire type {0}")]
    WireType(u64),
    #[error("a text field isn't UTF-8")]
    Utf8,
}

const STRING: u64 = 0;
const BINARY: u64 = 1;

impl CastMessage {
    pub fn text(
        source: impl Into<String>,
        destination: impl Into<String>,
        namespace: impl Into<String>,
        payload: impl Into<String>,
    ) -> Self {
        Self {
            source: source.into(),
            destination: destination.into(),
            namespace: namespace.into(),
            payload: Payload::Text(payload.into()),
        }
    }

    /// The protobuf encoding, without the length in front.
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(64 + self.payload_len());
        put_varint_field(&mut out, 1, 0);
        put_bytes_field(&mut out, 2, self.source.as_bytes());
        put_bytes_field(&mut out, 3, self.destination.as_bytes());
        put_bytes_field(&mut out, 4, self.namespace.as_bytes());
        match &self.payload {
            Payload::Text(text) => {
                put_varint_field(&mut out, 5, STRING);
                put_bytes_field(&mut out, 6, text.as_bytes());
            }
            Payload::Binary(bytes) => {
                put_varint_field(&mut out, 5, BINARY);
                put_bytes_field(&mut out, 7, bytes);
            }
        }
        out
    }

    /// The message with its length in front, ready to write.
    pub fn frame(&self) -> Vec<u8> {
        let body = self.encode();
        let mut out = Vec::with_capacity(4 + body.len());
        out.extend_from_slice(&(body.len() as u32).to_be_bytes());
        out.extend_from_slice(&body);
        out
    }

    fn payload_len(&self) -> usize {
        match &self.payload {
            Payload::Text(text) => text.len(),
            Payload::Binary(bytes) => bytes.len(),
        }
    }

    pub fn decode(mut bytes: &[u8]) -> Result<Self, DecodeError> {
        let mut message = Self::text("", "", "", "");
        let mut payload_type = STRING;
        let mut text = None;
        let mut binary = None;
        while !bytes.is_empty() {
            let key = take_varint(&mut bytes)?;
            let (field, wire_type) = (key >> 3, key & 7);
            match wire_type {
                0 => {
                    let value = take_varint(&mut bytes)?;
                    if field == 5 {
                        payload_type = value;
                    }
                }
                2 => {
                    let len = usize::try_from(take_varint(&mut bytes)?)
                        .map_err(|_| DecodeError::Truncated)?;
                    if len > bytes.len() {
                        return Err(DecodeError::Truncated);
                    }
                    let (value, rest) = bytes.split_at(len);
                    bytes = rest;
                    let as_text =
                        || String::from_utf8(value.to_vec()).map_err(|_| DecodeError::Utf8);
                    match field {
                        2 => message.source = as_text()?,
                        3 => message.destination = as_text()?,
                        4 => message.namespace = as_text()?,
                        6 => text = Some(as_text()?),
                        7 => binary = Some(value.to_vec()),
                        _ => {}
                    }
                }
                1 => skip(&mut bytes, 8)?,
                5 => skip(&mut bytes, 4)?,
                other => return Err(DecodeError::WireType(other)),
            }
        }
        message.payload = match payload_type {
            BINARY => Payload::Binary(binary.unwrap_or_default()),
            _ => Payload::Text(text.unwrap_or_default()),
        };
        Ok(message)
    }
}

fn put_varint(out: &mut Vec<u8>, mut value: u64) {
    while value >= 0x80 {
        out.push((value as u8) | 0x80);
        value >>= 7;
    }
    out.push(value as u8);
}

fn put_varint_field(out: &mut Vec<u8>, field: u64, value: u64) {
    put_varint(out, field << 3);
    put_varint(out, value);
}

fn put_bytes_field(out: &mut Vec<u8>, field: u64, value: &[u8]) {
    put_varint(out, (field << 3) | 2);
    put_varint(out, value.len() as u64);
    out.extend_from_slice(value);
}

fn take_varint(bytes: &mut &[u8]) -> Result<u64, DecodeError> {
    let mut value = 0u64;
    for shift in (0..64).step_by(7) {
        let (&byte, rest) = bytes.split_first().ok_or(DecodeError::Truncated)?;
        *bytes = rest;
        value |= u64::from(byte & 0x7f) << shift;
        if byte & 0x80 == 0 {
            return Ok(value);
        }
    }
    Err(DecodeError::Truncated)
}

fn skip(bytes: &mut &[u8], len: usize) -> Result<(), DecodeError> {
    if bytes.len() < len {
        return Err(DecodeError::Truncated);
    }
    *bytes = &bytes[len..];
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_like_protobuf() {
        let message = CastMessage::text("sender-0", "receiver-0", "urn:x", r#"{"a":1}"#);
        let bytes = message.encode();
        // Field 1 (varint 0), then the strings with tag and length.
        assert_eq!(&bytes[..4], &[0x08, 0x00, 0x12, 8]);
        assert_eq!(&bytes[4..12], b"sender-0");
        assert_eq!(&bytes[12..14], &[0x1a, 10]);
        assert_eq!(&bytes[24..26], &[0x22, 5]);
        assert_eq!(&bytes[31..35], &[0x28, 0x00, 0x32, 7]);
        assert_eq!(&bytes[35..], br#"{"a":1}"#);
    }

    #[test]
    fn round_trips() {
        let long = "x".repeat(300); // a two-byte length
        let message = CastMessage::text("a", "b", "urn:x-cast:com.google.cast.media", long);
        assert_eq!(CastMessage::decode(&message.encode()).unwrap(), message);
        let binary = CastMessage {
            payload: Payload::Binary(vec![1, 2, 3]),
            ..message.clone()
        };
        assert_eq!(CastMessage::decode(&binary.encode()).unwrap(), binary);
        let frame = message.frame();
        assert_eq!(
            u32::from_be_bytes(frame[..4].try_into().unwrap()) as usize,
            frame.len() - 4
        );
    }

    #[test]
    fn skips_unknown_fields_and_rejects_truncation() {
        let mut bytes = CastMessage::text("a", "b", "c", "d").encode();
        // Field 8 (varint) and field 9 (fixed 32-bit), as newer senders add.
        bytes.extend_from_slice(&[0x40, 0x01, 0x4d, 0, 0, 0, 0]);
        assert_eq!(
            CastMessage::decode(&bytes).unwrap(),
            CastMessage::text("a", "b", "c", "d")
        );
        let full = CastMessage::text("a", "b", "c", "payload").encode();
        assert_eq!(
            CastMessage::decode(&full[..full.len() - 2]),
            Err(DecodeError::Truncated)
        );
    }
}
