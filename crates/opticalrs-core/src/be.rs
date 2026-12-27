use crate::error::{OpticalError, Result};

/// Read an unsigned 16-bit big-endian integer at `offset`.
#[inline(always)]
pub fn read_be_u16(data: &[u8], offset: usize) -> Option<u16> {
    let bytes = data.get(offset..offset.checked_add(2)?)?;
    Some(u16::from_be_bytes([bytes[0], bytes[1]]))
}

/// Read an unsigned 24-bit big-endian integer at `offset`.
#[inline(always)]
pub fn read_be_u24(data: &[u8], offset: usize) -> Option<u32> {
    let bytes = data.get(offset..offset.checked_add(3)?)?;
    Some(((bytes[0] as u32) << 16) | ((bytes[1] as u32) << 8) | (bytes[2] as u32))
}

/// Read an unsigned 32-bit big-endian integer at `offset`.
#[inline(always)]
pub fn read_be_u32(data: &[u8], offset: usize) -> Option<u32> {
    let bytes = data.get(offset..offset.checked_add(4)?)?;
    Some(u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
}

/// Read an unsigned 64-bit big-endian integer at `offset`.
#[inline(always)]
pub fn read_be_u64(data: &[u8], offset: usize) -> Option<u64> {
    let bytes = data.get(offset..offset.checked_add(8)?)?;
    Some(u64::from_be_bytes([
        bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7],
    ]))
}

/// Read an unsigned 16-bit little-endian integer at `offset`.
#[inline(always)]
pub fn read_le_u16(data: &[u8], offset: usize) -> Option<u16> {
    let bytes = data.get(offset..offset.checked_add(2)?)?;
    Some(u16::from_le_bytes([bytes[0], bytes[1]]))
}

/// Read an unsigned 32-bit little-endian integer at `offset`.
#[inline(always)]
pub fn read_le_u32(data: &[u8], offset: usize) -> Option<u32> {
    let bytes = data.get(offset..offset.checked_add(4)?)?;
    Some(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
}

/// Read an ISO9660 both-endian 16-bit integer (LSB followed by MSB).
#[inline(always)]
pub fn read_both_u16(data: &[u8], offset: usize) -> Option<u16> {
    let le = read_le_u16(data, offset)?;
    let _be = read_be_u16(data, offset.checked_add(2)?)?;
    Some(le)
}

/// Read an ISO9660 both-endian 32-bit integer (LSB followed by MSB).
#[inline(always)]
pub fn read_both_u32(data: &[u8], offset: usize) -> Option<u32> {
    let le = read_le_u32(data, offset)?;
    let _be = read_be_u32(data, offset.checked_add(4)?)?;
    Some(le)
}

/// Trim trailing ASCII spaces and NUL bytes from a fixed-size byte field.
#[inline]
pub fn trim_ascii_field(bytes: &[u8]) -> String {
    let end = bytes
        .iter()
        .rposition(|&b| b != 0 && b != b' ')
        .map_or(0, |i| i + 1);
    let slice = &bytes[..end];
    let mut out = String::with_capacity(slice.len());
    for &b in slice {
        if b.is_ascii_graphic() || b == b' ' {
            out.push(b as char);
        } else if b == 0 {
            break;
        } else {
            out.push('?');
        }
    }
    out
}

/// Bounds-checked, zero-copy big-endian cursor over a byte slice.
#[derive(Debug, Clone, Copy)]
pub struct BeCursor<'a> {
    data: &'a [u8],
    pos: usize,
    context: &'static str,
}

impl<'a> BeCursor<'a> {
    /// Create a new cursor at offset 0.
    #[inline]
    pub fn new(data: &'a [u8], context: &'static str) -> Self {
        Self {
            data,
            pos: 0,
            context,
        }
    }

    /// Create a new cursor starting at a specific offset.
    #[inline]
    pub fn at(data: &'a [u8], pos: usize, context: &'static str) -> Result<Self> {
        if pos > data.len() {
            return Err(OpticalError::OutOfBounds {
                context,
                offset: pos,
                len: 0,
                total: data.len(),
            });
        }
        Ok(Self { data, pos, context })
    }

    /// Current byte offset within the slice.
    #[inline(always)]
    pub fn pos(&self) -> usize {
        self.pos
    }

    /// Total length of the underlying slice.
    #[inline(always)]
    pub fn len(&self) -> usize {
        self.data.len()
    }

    /// True if no bytes remain.
    #[inline(always)]
    pub fn is_empty(&self) -> bool {
        self.pos >= self.data.len()
    }

    /// Number of bytes remaining from the current position.
    #[inline(always)]
    pub fn remaining(&self) -> usize {
        self.data.len().saturating_sub(self.pos)
    }

    /// Seek to an absolute position within bounds.
    #[inline]
    pub fn seek(&mut self, pos: usize) -> Result<()> {
        if pos > self.data.len() {
            return Err(OpticalError::OutOfBounds {
                context: self.context,
                offset: pos,
                len: 0,
                total: self.data.len(),
            });
        }
        self.pos = pos;
        Ok(())
    }

    /// Advance by `n` bytes.
    #[inline]
    pub fn skip(&mut self, n: usize) -> Result<()> {
        let end = self.pos.checked_add(n).ok_or(OpticalError::UnexpectedEof {
            context: self.context,
            offset: self.pos,
            needed: n,
            available: self.remaining(),
        })?;
        if end > self.data.len() {
            return Err(OpticalError::UnexpectedEof {
                context: self.context,
                offset: self.pos,
                needed: n,
                available: self.remaining(),
            });
        }
        self.pos = end;
        Ok(())
    }

    /// Borrow `n` bytes and advance.
    #[inline]
    pub fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        let end = self.pos.checked_add(n).ok_or(OpticalError::UnexpectedEof {
            context: self.context,
            offset: self.pos,
            needed: n,
            available: self.remaining(),
        })?;
        let slice = self
            .data
            .get(self.pos..end)
            .ok_or(OpticalError::UnexpectedEof {
                context: self.context,
                offset: self.pos,
                needed: n,
                available: self.remaining(),
            })?;
        self.pos = end;
        Ok(slice)
    }

    /// Read a fixed-size byte array `[u8; N]` and advance.
    #[inline]
    pub fn read_array<const N: usize>(&mut self) -> Result<[u8; N]> {
        let slice = self.take(N)?;
        let mut out = [0u8; N];
        out.copy_from_slice(slice);
        Ok(out)
    }

    /// Read a single byte.
    #[inline]
    pub fn read_u8(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }

    /// Read a big-endian `u16`.
    #[inline]
    pub fn read_u16(&mut self) -> Result<u16> {
        let b = self.take(2)?;
        Ok(u16::from_be_bytes([b[0], b[1]]))
    }

    /// Read a big-endian 24-bit unsigned integer into `u32`.
    #[inline]
    pub fn read_u24(&mut self) -> Result<u32> {
        let b = self.take(3)?;
        Ok(((b[0] as u32) << 16) | ((b[1] as u32) << 8) | (b[2] as u32))
    }

    /// Read a big-endian `u32`.
    #[inline]
    pub fn read_u32(&mut self) -> Result<u32> {
        let b = self.take(4)?;
        Ok(u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
    }

    /// Read a big-endian `u64`.
    #[inline]
    pub fn read_u64(&mut self) -> Result<u64> {
        let b = self.take(8)?;
        Ok(u64::from_be_bytes([
            b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7],
        ]))
    }

    /// Read a fixed-length ASCII string trimmed of trailing spaces/NULs.
    #[inline]
    pub fn read_ascii(&mut self, n: usize) -> Result<String> {
        Ok(trim_ascii_field(self.take(n)?))
    }

    /// Check that a byte range `offset..offset+len` fits inside the underlying slice.
    #[inline]
    pub fn subslice(&self, offset: usize, len: usize) -> Result<&'a [u8]> {
        let end = offset.checked_add(len).ok_or(OpticalError::OutOfBounds {
            context: self.context,
            offset,
            len,
            total: self.data.len(),
        })?;
        self.data.get(offset..end).ok_or(OpticalError::OutOfBounds {
            context: self.context,
            offset,
            len,
            total: self.data.len(),
        })
    }
}
