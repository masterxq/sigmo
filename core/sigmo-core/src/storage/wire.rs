// SPDX-License-Identifier: AGPL-3.0-or-later
//! Protobuf messages edited on the wire: a message is kept as its list of encoded fields, so that changing one
//! field leaves every other field byte for byte as it was, including fields this program does not know.
//! (prost drops unknown fields when it decodes, which would lose data other clients wrote into the storage
//! service.)

use anyhow::{bail, Result};

const VARINT: u8 = 0;
const I64: u8 = 1;
const LEN: u8 = 2;
const I32: u8 = 5;

/// A protobuf message as the sequence of its encoded fields (number, full encoding with tag).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Message {
    fields: Vec<(u32, Vec<u8>)>,
}

fn read_varint(buf: &[u8], pos: &mut usize) -> Result<u64> {
    let mut value = 0u64;
    for shift in (0..64).step_by(7) {
        let Some(&b) = buf.get(*pos) else { bail!("truncated varint") };
        *pos += 1;
        value |= u64::from(b & 0x7f) << shift;
        if b & 0x80 == 0 {
            return Ok(value);
        }
    }
    bail!("varint too long")
}

fn write_varint(out: &mut Vec<u8>, mut v: u64) {
    while v >= 0x80 {
        out.push((v as u8) | 0x80);
        v >>= 7;
    }
    out.push(v as u8);
}

fn tag(out: &mut Vec<u8>, number: u32, wire_type: u8) {
    write_varint(out, (u64::from(number) << 3) | u64::from(wire_type));
}

impl Message {
    /// Splits an encoded message into its fields. Groups (deprecated wire types 3 and 4) are not supported.
    pub fn parse(buf: &[u8]) -> Result<Self> {
        let mut fields = Vec::new();
        let mut pos = 0;
        while pos < buf.len() {
            let start = pos;
            let key = read_varint(buf, &mut pos)?;
            let number = u32::try_from(key >> 3)?;
            if number == 0 {
                bail!("field number 0");
            }
            match (key & 7) as u8 {
                VARINT => {
                    read_varint(buf, &mut pos)?;
                }
                I64 => pos += 8,
                LEN => {
                    let len = usize::try_from(read_varint(buf, &mut pos)?)?;
                    pos = pos.checked_add(len).ok_or_else(|| anyhow::anyhow!("length overflow"))?;
                }
                I32 => pos += 4,
                other => bail!("unsupported wire type {other}"),
            }
            if pos > buf.len() {
                bail!("truncated field {number}");
            }
            fields.push((number, buf[start..pos].to_vec()));
        }
        Ok(Self { fields })
    }

    pub fn encode(&self) -> Vec<u8> {
        self.fields.iter().flat_map(|(_, raw)| raw.iter().copied()).collect()
    }

    /// Removes every occurrence of field `number`.
    pub fn remove(&mut self, number: u32) {
        self.fields.retain(|(n, _)| *n != number);
    }

    /// Payloads of the length-delimited occurrences of field `number`, in order.
    pub fn bytes_fields(&self, number: u32) -> Vec<&[u8]> {
        self.fields
            .iter()
            .filter(|(n, _)| *n == number)
            .filter_map(|(_, raw)| {
                let mut pos = 0;
                let key = read_varint(raw, &mut pos).ok()?;
                if (key & 7) as u8 != LEN {
                    return None;
                }
                let len = read_varint(raw, &mut pos).ok()? as usize;
                raw.get(pos..pos + len)
            })
            .collect()
    }

    /// The last length-delimited occurrence of field `number` (protobuf: the last one counts).
    pub fn bytes_field(&self, number: u32) -> Option<&[u8]> {
        self.bytes_fields(number).pop()
    }

    /// The value of the last varint occurrence of field `number` (protobuf: the last one counts).
    pub fn varint_field(&self, number: u32) -> Option<u64> {
        self.fields.iter().rev().filter(|(n, _)| *n == number).find_map(|(_, raw)| {
            let mut pos = 0;
            let key = read_varint(raw, &mut pos).ok()?;
            if (key & 7) as u8 != VARINT {
                return None;
            }
            read_varint(raw, &mut pos).ok()
        })
    }

    /// Keeps only the occurrences of field `number` for which `keep` is true (given the payload).
    pub fn retain_bytes(&mut self, number: u32, mut keep: impl FnMut(&[u8]) -> bool) {
        self.fields.retain(|(n, raw)| {
            if *n != number {
                return true;
            }
            let mut pos = 0;
            let payload = read_varint(raw, &mut pos)
                .ok()
                .and_then(|_| read_varint(raw, &mut pos).ok())
                .and_then(|len| raw.get(pos..pos + len as usize));
            payload.is_none_or(&mut keep)
        });
    }

    /// Appends a length-delimited field.
    pub fn push_bytes(&mut self, number: u32, payload: &[u8]) {
        let mut raw = Vec::with_capacity(payload.len() + 6);
        tag(&mut raw, number, LEN);
        write_varint(&mut raw, payload.len() as u64);
        raw.extend_from_slice(payload);
        self.fields.push((number, raw));
    }

    /// Replaces field `number` by a varint (proto3: a zero value is left out).
    pub fn set_varint(&mut self, number: u32, value: u64) {
        self.remove(number);
        if value != 0 {
            let mut raw = Vec::with_capacity(11);
            tag(&mut raw, number, VARINT);
            write_varint(&mut raw, value);
            self.fields.push((number, raw));
        }
    }

    pub fn set_bool(&mut self, number: u32, value: bool) {
        self.set_varint(number, u64::from(value));
    }

    /// Replaces field `number` by a length-delimited field holding `payload`.
    pub fn set_bytes(&mut self, number: u32, payload: &[u8]) {
        self.remove(number);
        self.push_bytes(number, payload);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use presage::libsignal_service::prelude::ProtobufMessage;
    use presage::libsignal_service::proto::{ContactRecord, StorageRecord, storage_record};

    #[test]
    fn edit_keeps_unknown_fields() {
        let record = ContactRecord { aci: "a".into(), archived: true, muted_until_timestamp: 5, ..Default::default() };
        let mut bytes = record.encode_to_vec();
        // An unknown varint field 99 and an unknown length-delimited field 100.
        let mut extra = Message::default();
        extra.set_varint(99, 300);
        extra.push_bytes(100, b"future");
        bytes.extend(extra.encode());

        let mut m = Message::parse(&bytes).unwrap();
        m.set_bool(11, false);
        m.set_varint(13, u64::MAX);
        let out = m.encode();

        let decoded = ContactRecord::decode(out.as_slice()).unwrap();
        assert_eq!(decoded.aci, "a");
        assert!(!decoded.archived);
        assert_eq!(decoded.muted_until_timestamp, u64::MAX);
        let again = Message::parse(&out).unwrap();
        assert_eq!(again.bytes_field(100), Some(&b"future"[..]));
        assert_eq!(again.fields.iter().filter(|(n, _)| *n == 99).count(), 1);
    }

    #[test]
    fn nested_and_repeated() {
        let inner = ContactRecord { aci: "x".into(), ..Default::default() }.encode_to_vec();
        let record = StorageRecord { record: Some(storage_record::Record::Contact(ContactRecord::decode(inner.as_slice()).unwrap())) };
        let m = Message::parse(&record.encode_to_vec()).unwrap();
        assert_eq!(m.bytes_field(1), Some(inner.as_slice()));

        let mut list = Message::default();
        for p in [&b"one"[..], b"two", b"three"] {
            list.push_bytes(2, p);
        }
        list.retain_bytes(2, |p| p != b"two");
        assert_eq!(list.bytes_fields(2), vec![&b"one"[..], b"three"]);
        assert!(Message::parse(&[0x08]).is_err());
        assert!(Message::parse(&[0x12, 0x05, 1]).is_err());
    }
}
