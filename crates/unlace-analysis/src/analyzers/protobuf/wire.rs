//! The protobuf wire format: varints, tags and length-delimited payloads, read
//! with every length checked against the buffer.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WireType {
    Varint,
    Fixed64,
    Len,
    StartGroup,
    EndGroup,
    Fixed32,
}

impl WireType {
    fn from_bits(bits: u64) -> Option<WireType> {
        Some(match bits {
            0 => WireType::Varint,
            1 => WireType::Fixed64,
            2 => WireType::Len,
            3 => WireType::StartGroup,
            4 => WireType::EndGroup,
            5 => WireType::Fixed32,
            _ => return None,
        })
    }
}

/// One decoded field value.
#[derive(Debug, Clone, Copy)]
pub enum Value<'d> {
    Varint(u64),
    Fixed64(u64),
    Fixed32(u32),
    Bytes(&'d [u8]),
}

/// A cursor over one encoded message.
#[derive(Debug, Clone)]
pub struct Reader<'d> {
    data: &'d [u8],
    pos: usize,
}

/// The highest field number protobuf allows.
pub const MAX_FIELD: u32 = (1 << 29) - 1;

impl<'d> Reader<'d> {
    pub fn new(data: &'d [u8]) -> Reader<'d> {
        Reader { data, pos: 0 }
    }

    pub fn pos(&self) -> usize {
        self.pos
    }

    pub fn at_end(&self) -> bool {
        self.pos >= self.data.len()
    }

    pub fn varint(&mut self) -> Option<u64> {
        let mut value = 0u64;
        for i in 0..10 {
            let byte = *self.data.get(self.pos)?;
            self.pos += 1;
            if i == 9 && byte > 1 {
                return None;
            }
            value |= u64::from(byte & 0x7f) << (7 * i);
            if byte & 0x80 == 0 {
                return Some(value);
            }
        }
        None
    }

    /// The next field's number, wire type and value; `None` on any malformed
    /// or truncated field, or a group (descriptors never use them).
    pub fn field(&mut self) -> Option<(u32, Value<'d>)> {
        let tag = self.varint()?;
        let number = u32::try_from(tag >> 3).ok()?;
        if number == 0 || number > MAX_FIELD {
            return None;
        }
        let value = match WireType::from_bits(tag & 7)? {
            WireType::Varint => Value::Varint(self.varint()?),
            WireType::Fixed64 => Value::Fixed64(u64::from_le_bytes(self.take(8)?.try_into().ok()?)),
            WireType::Fixed32 => Value::Fixed32(u32::from_le_bytes(self.take(4)?.try_into().ok()?)),
            WireType::Len => {
                let len = usize::try_from(self.varint()?).ok()?;
                Value::Bytes(self.take(len)?)
            }
            WireType::StartGroup | WireType::EndGroup => return None,
        };
        Some((number, value))
    }

    fn take(&mut self, n: usize) -> Option<&'d [u8]> {
        let end = self.pos.checked_add(n)?;
        let out = self.data.get(self.pos..end)?;
        self.pos = end;
        Some(out)
    }
}

/// Every field of `data`, or `None` if any is malformed or the last one runs
/// past the end.
pub fn fields(data: &[u8]) -> Option<Vec<(u32, Value<'_>)>> {
    let mut r = Reader::new(data);
    let mut out = Vec::new();
    while !r.at_end() {
        out.push(r.field()?);
    }
    Some(out)
}

/// Append `value` as a varint.
pub fn put_varint(out: &mut Vec<u8>, mut value: u64) {
    while value >= 0x80 {
        out.push((value as u8) | 0x80);
        value >>= 7;
    }
    out.push(value as u8);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn varints_round_trip_and_overlong_ones_are_refused() {
        for v in [0u64, 1, 127, 128, 300, u64::from(u32::MAX), u64::MAX] {
            let mut buf = Vec::new();
            put_varint(&mut buf, v);
            assert_eq!(Reader::new(&buf).varint(), Some(v));
        }
        assert_eq!(Reader::new(&[0xff; 11]).varint(), None);
        assert_eq!(Reader::new(&[0x80]).varint(), None);
    }

    #[test]
    fn a_length_past_the_end_is_malformed() {
        assert!(fields(&[0x0a, 0x05, b'a']).is_none());
        assert!(fields(&[0x00]).is_none());
        let f = fields(&[0x0a, 0x01, b'a', 0x10, 0x07]).unwrap();
        assert_eq!(f.len(), 2);
    }
}
