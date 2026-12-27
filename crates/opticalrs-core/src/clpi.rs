//! Blu-ray CLPI clip information parser (`HDMV0100` / `HDMV0200` / `HDMV0300`).

use crate::be::BeCursor;
use crate::error::{OpticalError, Result};

const MAX_ATC_SEQ: usize = 64;
const MAX_STC_SEQ: usize = 256;
const MAX_PROGRAMS: usize = 128;
const MAX_STREAMS: usize = 256;
const MAX_EP_MAPS: usize = 64;
const MAX_EP_ENTRIES: usize = 65536;

/// ClipInfo metadata block.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClipInfo {
    pub clip_stream_type: u8,
    pub application_type: u8,
    pub is_atc_delta: bool,
    pub ts_recording_rate: u32,
    pub num_source_packets: u32,
}

/// System Time Clock (STC) sequence descriptor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StcSequence {
    pub pcr_pid: u16,
    pub spn_stc_start: u32,
    pub presentation_start_time: u32,
    pub presentation_end_time: u32,
}

/// Arrival Time Clock (ATC) sequence containing STC sequences.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AtcSequence {
    pub spn_atc_start: u32,
    pub offset_stc_id: u8,
    pub stc_sequences: Vec<StcSequence>,
}

/// Elementary stream entry inside ProgramInfo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClpiStream {
    pub pid: u16,
    pub coding_type: u8,
    pub format: u8,
    pub rate: u8,
    pub lang: [u8; 3],
}

/// ProgramInfo entry describing a PMT program and its elementary streams.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClpiProgram {
    pub spn_program_sequence_start: u32,
    pub program_map_pid: u16,
    pub num_groups: u8,
    pub streams: Vec<ClpiStream>,
}

/// Resolved seek point mapping a 45 kHz PTS timestamp to a Source Packet Number (SPN).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EpMapPoint {
    pub pts_45khz: u32,
    pub spn: u32,
    pub is_angle_change: bool,
}

/// EP_map table for a single elementary stream PID.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EpMap {
    pub pid: u16,
    pub ep_stream_type: u8,
    pub points: Vec<EpMapPoint>,
}

impl EpMap {
    /// Find the closest seek point with `pts_45khz <= target_pts` via binary search.
    #[inline]
    pub fn seek_pts_to_spn(&self, target_pts: u32) -> Option<EpMapPoint> {
        if self.points.is_empty() {
            return None;
        }
        let idx = self
            .points
            .partition_point(|p| p.pts_45khz <= target_pts)
            .saturating_sub(1);
        self.points.get(idx).copied()
    }

    /// Find the closest seek point with `spn <= target_spn` via binary search.
    #[inline]
    pub fn spn_to_pts(&self, target_spn: u32) -> Option<EpMapPoint> {
        if self.points.is_empty() {
            return None;
        }
        let idx = self
            .points
            .partition_point(|p| p.spn <= target_spn)
            .saturating_sub(1);
        self.points.get(idx).copied()
    }
}

/// Complete parsed Blu-ray CLPI file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClpiInfo {
    pub version: [u8; 4],
    pub clip_info: ClipInfo,
    pub atc_sequences: Vec<AtcSequence>,
    pub programs: Vec<ClpiProgram>,
    pub cpi_type: u8,
    pub ep_maps: Vec<EpMap>,
    pub has_extension_data: bool,
    pub extension_data_len: u32,
}

impl ClpiInfo {
    /// Lookup the SPN for a 45 kHz PTS across the first available EP_map.
    pub fn seek_pts_to_spn(&self, target_pts: u32) -> Option<EpMapPoint> {
        self.ep_maps.first()?.seek_pts_to_spn(target_pts)
    }

    /// Version string (e.g. `"0200"`).
    pub fn version_str(&self) -> &str {
        core::str::from_utf8(&self.version).unwrap_or("????")
    }
}

/// Parse a Blu-ray CLPI file from bytes.
pub fn parse_clpi(data: &[u8]) -> Result<ClpiInfo> {
    let mut cur = BeCursor::new(data, "clpi");
    let magic = cur.read_array::<4>()?;
    if &magic != b"HDMV" {
        return Err(OpticalError::InvalidMagic {
            context: "clpi",
            expected: "HDMV",
            found: magic,
        });
    }
    let version = cur.read_array::<4>()?;
    if !matches!(&version, b"0100" | b"0200" | b"0300") {
        return Err(OpticalError::UnsupportedVersion {
            context: "clpi",
            version,
        });
    }

    let seq_info_start = cur.read_u32()? as usize;
    let prog_info_start = cur.read_u32()? as usize;
    let cpi_start = cur.read_u32()? as usize;
    let _clip_mark_start = cur.read_u32()? as usize;
    let ext_start = cur.read_u32()? as usize;
    cur.skip(12)?; // reserved

    // ClipInfo immediately follows the 40-byte header.
    let clip_len = cur.read_u32()? as usize;
    let clip_end = cur
        .pos()
        .checked_add(clip_len)
        .ok_or(OpticalError::OutOfBounds {
            context: "clpi.clip_info",
            offset: cur.pos(),
            len: clip_len,
            total: data.len(),
        })?;
    if clip_end > data.len() || clip_len < 16 {
        return Err(OpticalError::OutOfBounds {
            context: "clpi.clip_info",
            offset: cur.pos(),
            len: clip_len,
            total: data.len(),
        });
    }
    let _reserved = cur.read_u16()?;
    let clip_stream_type = cur.read_u8()?;
    let application_type = cur.read_u8()?;
    let atc_flags = cur.read_u32()?;
    let is_atc_delta = (atc_flags & 0x01) != 0;
    let ts_recording_rate = cur.read_u32()?;
    let num_source_packets = cur.read_u32()?;
    let clip_info = ClipInfo {
        clip_stream_type,
        application_type,
        is_atc_delta,
        ts_recording_rate,
        num_source_packets,
    };

    // SequenceInfo.
    let atc_sequences = if seq_info_start != 0 {
        parse_sequence_info(data, seq_info_start)?
    } else {
        Vec::new()
    };

    // ProgramInfo.
    let programs = if prog_info_start != 0 {
        parse_program_info(data, prog_info_start)?
    } else {
        Vec::new()
    };

    // CPI / EP_map.
    let (cpi_type, ep_maps) = if cpi_start != 0 {
        parse_cpi(data, cpi_start)?
    } else {
        (0, Vec::new())
    };

    // ExtensionData bounds check.
    let (has_extension_data, extension_data_len) = if ext_start != 0 {
        let mut ext_cur = BeCursor::at(data, ext_start, "clpi.ext_data")?;
        let ext_len = ext_cur.read_u32()?;
        let ext_end =
            ext_cur
                .pos()
                .checked_add(ext_len as usize)
                .ok_or(OpticalError::OutOfBounds {
                    context: "clpi.ext_data",
                    offset: ext_cur.pos(),
                    len: ext_len as usize,
                    total: data.len(),
                })?;
        if ext_end > data.len() {
            return Err(OpticalError::OutOfBounds {
                context: "clpi.ext_data",
                offset: ext_cur.pos(),
                len: ext_len as usize,
                total: data.len(),
            });
        }
        (true, ext_len)
    } else {
        (false, 0)
    };

    Ok(ClpiInfo {
        version,
        clip_info,
        atc_sequences,
        programs,
        cpi_type,
        ep_maps,
        has_extension_data,
        extension_data_len,
    })
}

fn parse_sequence_info(data: &[u8], start: usize) -> Result<Vec<AtcSequence>> {
    let mut cur = BeCursor::at(data, start, "clpi.seq_info")?;
    let len = cur.read_u32()? as usize;
    if len == 0 {
        return Ok(Vec::new());
    }
    let end = cur
        .pos()
        .checked_add(len)
        .ok_or(OpticalError::OutOfBounds {
            context: "clpi.seq_info",
            offset: cur.pos(),
            len,
            total: data.len(),
        })?;
    if end > data.len() || len < 2 {
        return Err(OpticalError::OutOfBounds {
            context: "clpi.seq_info",
            offset: cur.pos(),
            len,
            total: data.len(),
        });
    }
    let _res = cur.read_u8()?;
    let num_atc = cur.read_u8()? as usize;
    if num_atc > MAX_ATC_SEQ {
        return Err(OpticalError::InvalidData {
            context: "clpi.seq_info",
            detail: "ATC sequence count exceeds safety cap",
        });
    }

    let mut atcs = Vec::with_capacity(num_atc);
    for _ in 0..num_atc {
        if cur.pos() + 6 > end {
            break;
        }
        let spn_atc_start = cur.read_u32()?;
        let num_stc = cur.read_u8()? as usize;
        let offset_stc_id = cur.read_u8()?;
        if num_stc > MAX_STC_SEQ {
            return Err(OpticalError::InvalidData {
                context: "clpi.seq_info",
                detail: "STC sequence count exceeds safety cap",
            });
        }
        let mut stcs = Vec::with_capacity(num_stc);
        for _ in 0..num_stc {
            if cur.pos() + 14 > end {
                break;
            }
            let pcr_pid = cur.read_u16()?;
            let spn_stc_start = cur.read_u32()?;
            let presentation_start_time = cur.read_u32()?;
            let presentation_end_time = cur.read_u32()?;
            stcs.push(StcSequence {
                pcr_pid,
                spn_stc_start,
                presentation_start_time,
                presentation_end_time,
            });
        }
        atcs.push(AtcSequence {
            spn_atc_start,
            offset_stc_id,
            stc_sequences: stcs,
        });
    }
    Ok(atcs)
}

fn parse_program_info(data: &[u8], start: usize) -> Result<Vec<ClpiProgram>> {
    let mut cur = BeCursor::at(data, start, "clpi.prog_info")?;
    let len = cur.read_u32()? as usize;
    if len == 0 {
        return Ok(Vec::new());
    }
    let end = cur
        .pos()
        .checked_add(len)
        .ok_or(OpticalError::OutOfBounds {
            context: "clpi.prog_info",
            offset: cur.pos(),
            len,
            total: data.len(),
        })?;
    if end > data.len() || len < 2 {
        return Err(OpticalError::OutOfBounds {
            context: "clpi.prog_info",
            offset: cur.pos(),
            len,
            total: data.len(),
        });
    }
    let _res = cur.read_u8()?;
    let num_prog = cur.read_u8()? as usize;
    if num_prog > MAX_PROGRAMS {
        return Err(OpticalError::InvalidData {
            context: "clpi.prog_info",
            detail: "program count exceeds safety cap",
        });
    }

    let mut programs = Vec::with_capacity(num_prog);
    for _ in 0..num_prog {
        if cur.pos() + 8 > end {
            break;
        }
        let spn_program_sequence_start = cur.read_u32()?;
        let program_map_pid = cur.read_u16()?;
        let num_streams = cur.read_u8()? as usize;
        let num_groups = cur.read_u8()?;
        if num_streams > MAX_STREAMS {
            return Err(OpticalError::InvalidData {
                context: "clpi.prog_info",
                detail: "stream count exceeds safety cap",
            });
        }
        let mut streams = Vec::with_capacity(num_streams);
        for _ in 0..num_streams {
            if cur.pos() + 3 > end {
                break;
            }
            let pid = cur.read_u16()?;
            let attr_len = cur.read_u8()? as usize;
            let attr_end = cur.pos().checked_add(attr_len).unwrap_or(end + 1);
            if attr_end > end {
                return Err(OpticalError::OutOfBounds {
                    context: "clpi.prog_info.stream",
                    offset: cur.pos(),
                    len: attr_len,
                    total: end,
                });
            }
            let attr = cur.take(attr_len)?;
            let coding_type = attr.first().copied().unwrap_or(0);
            let mut format = 0u8;
            let mut rate = 0u8;
            let mut lang = *b"und";
            if let Some(&b1) = attr.get(1) {
                if matches!(
                    coding_type,
                    0x01 | 0x02 | 0x1B | 0x20 | 0x24 | 0xEA | 0x03 | 0x04 | 0x80
                        ..=0x86 | 0xA1 | 0xA2
                ) {
                    format = (b1 >> 4) & 0x0F;
                    rate = b1 & 0x0F;
                }
            }
            let lang_off = match coding_type {
                0x03 | 0x04 | 0x80..=0x86 | 0xA1 | 0xA2 | 0x92 => Some(2),
                0x90 | 0x91 => Some(1),
                _ => None,
            };
            if let Some(off) = lang_off {
                if let Some(l) = attr.get(off..off + 3) {
                    if l.iter().all(|c| c.is_ascii_graphic()) {
                        lang = [l[0], l[1], l[2]];
                    }
                }
            }
            streams.push(ClpiStream {
                pid,
                coding_type,
                format,
                rate,
                lang,
            });
        }
        programs.push(ClpiProgram {
            spn_program_sequence_start,
            program_map_pid,
            num_groups,
            streams,
        });
    }
    Ok(programs)
}

fn parse_cpi(data: &[u8], start: usize) -> Result<(u8, Vec<EpMap>)> {
    let mut cur = BeCursor::at(data, start, "clpi.cpi")?;
    let len = cur.read_u32()? as usize;
    if len == 0 {
        return Ok((0, Vec::new()));
    }
    let end = cur
        .pos()
        .checked_add(len)
        .ok_or(OpticalError::OutOfBounds {
            context: "clpi.cpi",
            offset: cur.pos(),
            len,
            total: data.len(),
        })?;
    if end > data.len() || len < 4 {
        return Err(OpticalError::OutOfBounds {
            context: "clpi.cpi",
            offset: cur.pos(),
            len,
            total: data.len(),
        });
    }

    let cpi_body_start = cur.pos();
    let _res0 = cur.read_u8()?;
    let cpi_type = cur.read_u8()? & 0x0F;
    let _res1 = cur.read_u8()?;
    let num_stream_pid = cur.read_u8()? as usize;
    if num_stream_pid > MAX_EP_MAPS {
        return Err(OpticalError::InvalidData {
            context: "clpi.cpi",
            detail: "EP_map PID count exceeds safety cap",
        });
    }

    let mut headers = Vec::with_capacity(num_stream_pid);
    for _ in 0..num_stream_pid {
        if cur.pos() + 12 > end {
            break;
        }
        let pid = cur.read_u16()?;
        // Layout: 10 bits reserved + 4 bits ep_stream_type + 16 bits num_ep_coarse
        //       + 18 bits num_ep_fine + 32 bits ep_map_start_addr = 10 bytes.
        let header_bytes = cur.take(10)?;
        let bits_hi = u16::from_be_bytes([header_bytes[0], header_bytes[1]]);
        let ep_stream_type = ((bits_hi >> 2) & 0x0F) as u8;
        let num_ep_coarse = (((bits_hi & 0x03) as u32) << 14)
            | ((header_bytes[2] as u32) << 6)
            | ((header_bytes[3] as u32) >> 2);
        let num_ep_fine = (((header_bytes[3] & 0x03) as u32) << 16)
            | ((header_bytes[4] as u32) << 8)
            | (header_bytes[5] as u32);
        let ep_map_start_addr = u32::from_be_bytes([
            header_bytes[6],
            header_bytes[7],
            header_bytes[8],
            header_bytes[9],
        ]) as usize;

        if num_ep_coarse as usize > MAX_EP_ENTRIES || num_ep_fine as usize > MAX_EP_ENTRIES {
            return Err(OpticalError::InvalidData {
                context: "clpi.cpi",
                detail: "EP_map entry count exceeds safety cap",
            });
        }
        headers.push((
            pid,
            ep_stream_type,
            num_ep_coarse as usize,
            num_ep_fine as usize,
            ep_map_start_addr,
        ));
    }

    let mut ep_maps = Vec::with_capacity(headers.len());
    for (pid, ep_stream_type, num_coarse, num_fine, rel_addr) in headers {
        let base = match cpi_body_start.checked_add(rel_addr) {
            Some(b) if b + 4 <= end => b,
            _ => continue,
        };
        let mut ecur = BeCursor::at(data, base, "clpi.ep_map")?;
        let fine_rel = ecur.read_u32()? as usize;
        let fine_base = match base.checked_add(fine_rel) {
            Some(b) if b <= end => b,
            _ => continue,
        };

        let mut coarse = Vec::with_capacity(num_coarse);
        for _ in 0..num_coarse {
            if ecur.pos() + 8 > end {
                break;
            }
            let w0 = ecur.read_u32()?;
            let spn_coarse = ecur.read_u32()?;
            let ref_ep_fine_id = (w0 >> 14) as usize;
            let pts_ep_coarse = w0 & 0x3FFF;
            coarse.push((ref_ep_fine_id, pts_ep_coarse, spn_coarse));
        }

        let mut fcur = BeCursor::at(data, fine_base, "clpi.ep_fine")?;
        let mut fine = Vec::with_capacity(num_fine);
        for _ in 0..num_fine {
            if fcur.pos() + 4 > end {
                break;
            }
            let w = fcur.read_u32()?;
            let is_angle_change = (w & 0x8000_0000) != 0;
            let pts_ep_fine = (w >> 17) & 0x07FF;
            let spn_ep_fine = w & 0x0001_FFFF;
            fine.push((is_angle_change, pts_ep_fine, spn_ep_fine));
        }

        let mut points = Vec::new();
        for (i, &(fine_start, pts_c, spn_c)) in coarse.iter().enumerate() {
            let fine_end = coarse
                .get(i + 1)
                .map(|c| c.0)
                .unwrap_or(fine.len())
                .min(fine.len());
            if fine_start >= fine_end {
                // Emit the coarse entry directly if no fine slice is attached.
                points.push(EpMapPoint {
                    pts_45khz: (pts_c & !1) << 18,
                    spn: spn_c,
                    is_angle_change: false,
                });
                continue;
            }
            for &(is_angle_change, pts_f, spn_f) in &fine[fine_start..fine_end] {
                // Match libbluray 45 kHz reconstruction formula.
                let pts_45khz = (pts_c << 18).wrapping_add(pts_f << 8);
                let spn = (spn_c & !0x0001_FFFF) | spn_f;
                points.push(EpMapPoint {
                    pts_45khz,
                    spn,
                    is_angle_change,
                });
            }
        }
        points.sort_by_key(|p| p.pts_45khz);
        ep_maps.push(EpMap {
            pid,
            ep_stream_type,
            points,
        });
    }

    Ok((cpi_type, ep_maps))
}
