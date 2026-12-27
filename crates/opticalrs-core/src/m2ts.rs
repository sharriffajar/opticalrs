//! Zero-copy Blu-ray M2TS (192-byte BDAV MPEG-2 Transport Stream) packet iterator.

use core::slice::ChunksExact;

/// Size of a single M2TS packet (4-byte TP_extra_header + 188-byte TS packet).
pub const M2TS_PACKET_SIZE: usize = 192;
/// Size of a standard MPEG-2 TS packet.
pub const TS_PACKET_SIZE: usize = 188;
/// MPEG-2 TS sync byte.
pub const TS_SYNC_BYTE: u8 = 0x47;

/// Decoded zero-copy view of a single 192-byte M2TS packet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct M2tsPacket<'a> {
    /// 2-bit copy permission indicator from `TP_extra_header`.
    pub copy_permission: u8,
    /// 30-bit arrival time stamp (27 MHz clock) from `TP_extra_header`.
    pub arrival_timestamp: u32,
    /// Transport error indicator flag.
    pub transport_error: bool,
    /// Payload unit start indicator (PUSI).
    pub payload_unit_start: bool,
    /// Transport priority flag.
    pub transport_priority: bool,
    /// 13-bit packet identifier (PID).
    pub pid: u16,
    /// 2-bit transport scrambling control.
    pub scrambling_control: u8,
    /// 2-bit adaptation field control (1=payload, 2=adaptation, 3=both).
    pub adaptation_field_control: u8,
    /// 4-bit continuity counter.
    pub continuity_counter: u8,
    /// Optional 90 kHz PTS extracted from a PES header when `payload_unit_start` is true.
    pub pts_90khz: Option<u64>,
    /// Optional 90 kHz DTS extracted from a PES header when `payload_unit_start` is true.
    pub dts_90khz: Option<u64>,
    /// Raw 188-byte MPEG-2 TS packet slice (starting with `0x47`).
    pub ts_packet: &'a [u8],
    /// Payload slice after adaptation field (empty if no payload present).
    pub payload: &'a [u8],
}

impl<'a> M2tsPacket<'a> {
    /// Parse a single 192-byte M2TS packet without allocating.
    #[inline(always)]
    pub fn parse(raw: &'a [u8]) -> Option<Self> {
        if raw.len() < M2TS_PACKET_SIZE {
            return None;
        }
        let ts = &raw[4..M2TS_PACKET_SIZE];
        if ts[0] != TS_SYNC_BYTE {
            return None;
        }

        let extra = u32::from_be_bytes([raw[0], raw[1], raw[2], raw[3]]);
        let copy_permission = ((extra >> 30) & 0x03) as u8;
        let arrival_timestamp = extra & 0x3FFF_FFFF;

        let b1 = ts[1];
        let b2 = ts[2];
        let b3 = ts[3];

        let transport_error = (b1 & 0x80) != 0;
        let payload_unit_start = (b1 & 0x40) != 0;
        let transport_priority = (b1 & 0x20) != 0;
        let pid = (((b1 & 0x1F) as u16) << 8) | (b2 as u16);
        let scrambling_control = (b3 >> 6) & 0x03;
        let adaptation_field_control = (b3 >> 4) & 0x03;
        let continuity_counter = b3 & 0x0F;

        let payload_offset = match adaptation_field_control {
            0x01 => 4,
            0x03 => {
                let af_len = *ts.get(4)? as usize;
                let off = 5usize.checked_add(af_len)?;
                if off > TS_PACKET_SIZE {
                    return None;
                }
                off
            }
            _ => TS_PACKET_SIZE,
        };

        let payload = &ts[payload_offset..];
        let (pts_90khz, dts_90khz) = if payload_unit_start && payload.len() >= 14 {
            extract_pes_timestamps(payload)
        } else {
            (None, None)
        };

        Some(Self {
            copy_permission,
            arrival_timestamp,
            transport_error,
            payload_unit_start,
            transport_priority,
            pid,
            scrambling_control,
            adaptation_field_control,
            continuity_counter,
            pts_90khz,
            dts_90khz,
            ts_packet: ts,
            payload,
        })
    }

    /// Convert the packet's 90 kHz PTS (if present) to Blu-ray's 45 kHz clock.
    #[inline(always)]
    pub fn pts_45khz(&self) -> Option<u32> {
        self.pts_90khz.map(|p| (p >> 1) as u32)
    }
}

/// Extract optional `(PTS, DTS)` in 90 kHz ticks from the start of a PES packet.
#[inline(always)]
pub fn extract_pes_timestamps(pes: &[u8]) -> (Option<u64>, Option<u64>) {
    if pes.len() < 14 || pes[0] != 0x00 || pes[1] != 0x00 || pes[2] != 0x01 {
        return (None, None);
    }
    let stream_id = pes[3];
    // Streams without PTS/DTS extension header.
    if matches!(
        stream_id,
        0xBC | 0xBE | 0xBF | 0xF0 | 0xF1 | 0xFF | 0xF2 | 0xF8
    ) {
        return (None, None);
    }
    let flags = pes[7];
    let pts_dts_flags = (flags >> 6) & 0x03;
    let header_data_len = pes[8] as usize;
    if header_data_len < 5 || pts_dts_flags == 0 {
        return (None, None);
    }
    let pts = decode_pes_timestamp(&pes[9..14]);
    let dts = if pts_dts_flags == 0x03 && header_data_len >= 10 && pes.len() >= 19 {
        decode_pes_timestamp(&pes[14..19])
    } else {
        None
    };
    (pts, dts)
}

#[inline(always)]
fn decode_pes_timestamp(b: &[u8]) -> Option<u64> {
    if b.len() < 5 {
        return None;
    }
    // Check marker bits (LSB of bytes 0, 2, 4 must be 1).
    if (b[0] & 0x01) == 0 || (b[2] & 0x01) == 0 || (b[4] & 0x01) == 0 {
        return None;
    }
    let hi = ((b[0] as u64) >> 1) & 0x07;
    let mid_hi = b[1] as u64;
    let mid_lo = (b[2] as u64) >> 1;
    let lo_hi = b[3] as u64;
    let lo_lo = (b[4] as u64) >> 1;
    Some((hi << 30) | (mid_hi << 22) | (mid_lo << 15) | (lo_hi << 7) | lo_lo)
}

/// Zero-copy iterator over 192-byte M2TS packets in a byte slice.
///
/// Uses `chunks_exact(192)` to eliminate per-packet slice bounds checks.
/// Invalid packets (missing `0x47` sync byte) are counted and skipped.
#[derive(Debug, Clone)]
pub struct M2tsIter<'a> {
    chunks: ChunksExact<'a, u8>,
    offset: usize,
    invalid_packets: usize,
}

impl<'a> M2tsIter<'a> {
    /// Create a new iterator over `data`.
    #[inline]
    pub fn new(data: &'a [u8]) -> Self {
        Self {
            chunks: data.chunks_exact(M2TS_PACKET_SIZE),
            offset: 0,
            invalid_packets: 0,
        }
    }

    /// Current byte offset within the input slice.
    #[inline(always)]
    pub fn offset(&self) -> usize {
        self.offset
    }

    /// Number of skipped/invalid packets encountered so far.
    #[inline(always)]
    pub fn invalid_packets(&self) -> usize {
        self.invalid_packets
    }

    /// Trailing incomplete packet bytes left after iteration finishes.
    #[inline(always)]
    pub fn remainder(&self) -> &'a [u8] {
        self.chunks.remainder()
    }
}

impl<'a> Iterator for M2tsIter<'a> {
    type Item = M2tsPacket<'a>;

    #[inline(always)]
    fn next(&mut self) -> Option<Self::Item> {
        for chunk in self.chunks.by_ref() {
            self.offset += M2TS_PACKET_SIZE;
            if let Some(pkt) = M2tsPacket::parse(chunk) {
                return Some(pkt);
            }
            self.invalid_packets += 1;
        }
        None
    }
}

/// Fast zero-copy packet counter and PID/PTS summary scanner for M2TS streams.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct M2tsStats {
    pub total_packets: usize,
    pub invalid_packets: usize,
    pub total_payload_bytes: usize,
    pub first_pts_90khz: Option<u64>,
    pub last_pts_90khz: Option<u64>,
    pub unique_pids: Vec<u16>,
}

/// Scan an M2TS buffer without allocating per packet.
pub fn scan_m2ts(data: &[u8]) -> M2tsStats {
    let mut stats = M2tsStats::default();
    let mut iter = M2tsIter::new(data);
    for pkt in iter.by_ref() {
        stats.total_packets += 1;
        stats.total_payload_bytes += pkt.payload.len();
        if let Some(pts) = pkt.pts_90khz {
            if stats.first_pts_90khz.is_none() {
                stats.first_pts_90khz = Some(pts);
            }
            stats.last_pts_90khz = Some(pts);
        }
        if !stats.unique_pids.contains(&pkt.pid) {
            stats.unique_pids.push(pkt.pid);
        }
    }
    stats.invalid_packets = iter.invalid_packets();
    stats.unique_pids.sort_unstable();
    stats
}
