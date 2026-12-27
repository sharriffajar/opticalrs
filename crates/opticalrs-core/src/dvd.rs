//! DVD IFO (`DVDVIDEO-VMG` / `DVDVIDEO-VTS`) parser and 2048-byte MPEG-2 PS VOB scanner.

use crate::be::{read_be_u16, read_be_u32};
use crate::error::{OpticalError, Result};

/// Standard DVD logical sector size in bytes.
pub const DVD_SECTOR_SIZE: usize = 2048;

const MAX_PGCS: usize = 1024;
const MAX_CELLS: usize = 4096;

/// DVD IFO file domain type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DvdIfoKind {
    /// Video Manager (`VIDEO_TS.IFO`, magic `DVDVIDEO-VMG`).
    Vmg,
    /// Video Title Set (`VTS_XX_0.IFO`, magic `DVDVIDEO-VTS`).
    Vts,
}

/// DVD video stream attributes (2 bytes).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DvdVideoAttr {
    pub mpeg_version: u8,
    pub tv_system: u8,
    pub aspect_ratio: u8,
    pub resolution_code: u8,
}

impl DvdVideoAttr {
    pub fn from_bytes(b: [u8; 2]) -> Self {
        Self {
            mpeg_version: (b[0] >> 6) & 0x03,
            tv_system: (b[0] >> 4) & 0x03,
            aspect_ratio: (b[0] >> 2) & 0x03,
            resolution_code: (b[1] >> 3) & 0x03,
        }
    }
}

/// DVD audio stream attributes (8 bytes).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DvdAudioAttr {
    pub coding_mode: u8,
    pub has_language: bool,
    pub channels: u8,
    pub sample_rate_code: u8,
    pub lang: [u8; 2],
}

impl DvdAudioAttr {
    pub fn from_bytes(b: [u8; 8]) -> Self {
        let coding_mode = (b[0] >> 5) & 0x07;
        let has_language = ((b[0] >> 2) & 0x03) == 1;
        let sample_rate_code = (b[1] >> 4) & 0x03;
        let channels = (b[1] & 0x07).saturating_add(1);
        let lang = if has_language && b[2].is_ascii_graphic() && b[3].is_ascii_graphic() {
            [b[2], b[3]]
        } else {
            *b"--"
        };
        Self {
            coding_mode,
            has_language,
            channels,
            sample_rate_code,
            lang,
        }
    }

    pub fn lang_str(&self) -> &str {
        core::str::from_utf8(&self.lang).unwrap_or("--")
    }
}

/// DVD subpicture stream attributes (6 bytes).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DvdSubpicAttr {
    pub coding_mode: u8,
    pub lang: [u8; 2],
}

impl DvdSubpicAttr {
    pub fn from_bytes(b: [u8; 6]) -> Self {
        let coding_mode = (b[0] >> 5) & 0x07;
        let has_lang = (b[0] & 0x03) == 1;
        let lang = if has_lang && b[2].is_ascii_graphic() && b[3].is_ascii_graphic() {
            [b[2], b[3]]
        } else {
            *b"--"
        };
        Self { coding_mode, lang }
    }

    pub fn lang_str(&self) -> &str {
        core::str::from_utf8(&self.lang).unwrap_or("--")
    }
}

/// BCD-encoded DVD playback time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DvdTime {
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
    pub frame: u8,
    pub frame_rate_code: u8,
}

impl DvdTime {
    pub fn from_bytes(b: [u8; 4]) -> Self {
        Self {
            hour: bcd(b[0]),
            minute: bcd(b[1]),
            second: bcd(b[2]),
            frame: bcd(b[3] & 0x3F),
            frame_rate_code: (b[3] >> 6) & 0x03,
        }
    }

    /// Total duration in seconds (truncated).
    pub fn total_seconds(&self) -> u32 {
        (self.hour as u32) * 3600 + (self.minute as u32) * 60 + (self.second as u32)
    }
}

#[inline(always)]
fn bcd(v: u8) -> u8 {
    ((v >> 4) & 0x0F).saturating_mul(10) + (v & 0x0F)
}

/// Single DVD PGC cell playback descriptor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DvdCellPlayback {
    pub cell_index: u8,
    pub still_time: u8,
    pub playback_time: DvdTime,
    pub first_sector: u32,
    pub last_sector: u32,
}

/// Parsed DVD Program Chain (PGC).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DvdPgc {
    pub pgc_index: usize,
    pub num_programs: u8,
    pub num_cells: u8,
    pub playback_time: DvdTime,
    /// Program map: starting cell number (1-indexed) for each chapter/program.
    pub program_map: Vec<u8>,
    pub cells: Vec<DvdCellPlayback>,
}

/// Parsed DVD IFO header and structure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DvdIfo {
    pub kind: DvdIfoKind,
    pub version_major: u8,
    pub version_minor: u8,
    pub last_sector: u32,
    pub video_attr: DvdVideoAttr,
    pub audio_attrs: Vec<DvdAudioAttr>,
    pub subpic_attrs: Vec<DvdSubpicAttr>,
    pub pgcs: Vec<DvdPgc>,
}

/// Parse a DVD IFO file (`DVDVIDEO-VMG` or `DVDVIDEO-VTS`).
pub fn parse_dvd_ifo(data: &[u8]) -> Result<DvdIfo> {
    if data.len() < 0x0260 {
        return Err(OpticalError::UnexpectedEof {
            context: "dvd.ifo",
            offset: 0,
            needed: 0x0260,
            available: data.len(),
        });
    }

    let kind = if data.starts_with(b"DVDVIDEO-VMG") {
        DvdIfoKind::Vmg
    } else if data.starts_with(b"DVDVIDEO-VTS") {
        DvdIfoKind::Vts
    } else {
        return Err(OpticalError::InvalidMagic {
            context: "dvd.ifo",
            expected: "DVDVIDEO-VMG or DVDVIDEO-VTS",
            found: [data[0], data[1], data[2], data[3]],
        });
    };

    let last_sector = read_be_u32(data, 0x0C).unwrap_or(0);
    let spec_ver = data[0x21];
    let version_major = (spec_ver >> 4) & 0x0F;
    let version_minor = spec_ver & 0x0F;

    let (video_attr_off, audio_cnt_off, audio_attr_off, subp_cnt_off, subp_attr_off, pgci_ptr_off) =
        match kind {
            DvdIfoKind::Vmg => (0x100, 0x102, 0x104, 0x154, 0x156, 0x0C8),
            DvdIfoKind::Vts => (0x200, 0x202, 0x204, 0x254, 0x256, 0x0CC),
        };

    let video_attr = DvdVideoAttr::from_bytes([data[video_attr_off], data[video_attr_off + 1]]);

    let num_audio = (read_be_u16(data, audio_cnt_off).unwrap_or(0) as usize).min(8);
    let mut audio_attrs = Vec::with_capacity(num_audio);
    for i in 0..num_audio {
        let off = audio_attr_off + i * 8;
        if let Some(s) = data.get(off..off + 8) {
            let mut arr = [0u8; 8];
            arr.copy_from_slice(s);
            audio_attrs.push(DvdAudioAttr::from_bytes(arr));
        }
    }

    let num_subp = (read_be_u16(data, subp_cnt_off).unwrap_or(0) as usize).min(32);
    let mut subpic_attrs = Vec::with_capacity(num_subp);
    for i in 0..num_subp {
        let off = subp_attr_off + i * 6;
        if let Some(s) = data.get(off..off + 6) {
            let mut arr = [0u8; 6];
            arr.copy_from_slice(s);
            subpic_attrs.push(DvdSubpicAttr::from_bytes(arr));
        }
    }

    let mut pgcs = Vec::new();
    let pgci_sector = read_be_u32(data, pgci_ptr_off).unwrap_or(0) as usize;
    if pgci_sector != 0 {
        if let Some(pgci_off) = pgci_sector.checked_mul(DVD_SECTOR_SIZE) {
            if pgci_off + 8 <= data.len() {
                pgcs = parse_pgcit(&data[pgci_off..])?;
            }
        }
    }

    Ok(DvdIfo {
        kind,
        version_major,
        version_minor,
        last_sector,
        video_attr,
        audio_attrs,
        subpic_attrs,
        pgcs,
    })
}

fn parse_pgcit(table: &[u8]) -> Result<Vec<DvdPgc>> {
    let num_pgcs = read_be_u16(table, 0).unwrap_or(0) as usize;
    if num_pgcs > MAX_PGCS {
        return Err(OpticalError::InvalidData {
            context: "dvd.pgcit",
            detail: "PGC count exceeds safety cap",
        });
    }
    let table_end = (read_be_u32(table, 4).unwrap_or(0) as usize)
        .saturating_add(1)
        .min(table.len());

    let mut pgcs = Vec::with_capacity(num_pgcs);
    for idx in 0..num_pgcs {
        let srp_off = 8 + idx * 8;
        if srp_off + 8 > table_end {
            break;
        }
        let pgc_rel = match read_be_u32(table, srp_off + 4) {
            Some(v) => v as usize,
            None => break,
        };
        if pgc_rel + 0xEC > table_end {
            continue;
        }
        let pgc = &table[pgc_rel..table_end];
        let num_programs = pgc[2];
        let num_cells = pgc[3];
        if num_cells as usize > MAX_CELLS {
            continue;
        }
        let playback_time = DvdTime::from_bytes([pgc[4], pgc[5], pgc[6], pgc[7]]);
        let prog_map_off = read_be_u16(pgc, 0xE6).unwrap_or(0) as usize;
        let cell_pb_off = read_be_u16(pgc, 0xE8).unwrap_or(0) as usize;

        let mut program_map = Vec::new();
        if prog_map_off != 0 && prog_map_off + num_programs as usize <= pgc.len() {
            program_map.extend_from_slice(&pgc[prog_map_off..prog_map_off + num_programs as usize]);
        }

        let mut cells = Vec::new();
        if cell_pb_off != 0 {
            for c in 0..num_cells as usize {
                let coff = cell_pb_off + c * 24;
                if coff + 24 > pgc.len() {
                    break;
                }
                let entry = &pgc[coff..coff + 24];
                let still_time = entry[2];
                let c_time = DvdTime::from_bytes([entry[4], entry[5], entry[6], entry[7]]);
                let first_sector = read_be_u32(entry, 8).unwrap_or(0);
                let last_sector = read_be_u32(entry, 20).unwrap_or(0);
                cells.push(DvdCellPlayback {
                    cell_index: (c + 1) as u8,
                    still_time,
                    playback_time: c_time,
                    first_sector,
                    last_sector,
                });
            }
        }

        pgcs.push(DvdPgc {
            pgc_index: idx + 1,
            num_programs,
            num_cells,
            playback_time,
            program_map,
            cells,
        });
    }
    Ok(pgcs)
}

/// Decoded summary of a single 2048-byte MPEG-2 Program Stream VOB sector.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VobSector<'a> {
    /// Sector index (0-based within the input slice).
    pub sector_index: usize,
    /// System Clock Reference (SCR) base in 90 kHz ticks.
    pub scr_90khz: u64,
    /// Program mux rate (in 50 bytes/sec units).
    pub mux_rate: u32,
    /// First PES stream ID found after the pack header, if any.
    pub first_stream_id: Option<u8>,
    /// Optional PTS (90 kHz) from the first PES packet in this sector.
    pub first_pts_90khz: Option<u64>,
    /// Raw 2048-byte sector slice.
    pub raw: &'a [u8],
}

impl<'a> VobSector<'a> {
    /// Parse a single 2048-byte MPEG-2 PS pack sector without allocating.
    #[inline]
    pub fn parse(sector_index: usize, raw: &'a [u8]) -> Option<Self> {
        if raw.len() < DVD_SECTOR_SIZE {
            return None;
        }
        // Check MPEG-2 PS pack start code 0x000001BA.
        if raw[0] != 0x00 || raw[1] != 0x00 || raw[2] != 0x01 || raw[3] != 0xBA {
            return None;
        }
        // MPEG-2 pack header check: top two bits of byte 4 are '01'.
        if (raw[4] & 0xC0) != 0x40 {
            return None;
        }
        let scr_90khz = decode_scr_base(&raw[4..10]);
        let mux_rate = ((raw[10] as u32) << 14) | ((raw[11] as u32) << 6) | ((raw[12] as u32) >> 2);
        let stuffing_len = (raw[13] & 0x07) as usize;
        let pes_off = 14 + stuffing_len;

        let (first_stream_id, first_pts_90khz) = if pes_off + 6 <= DVD_SECTOR_SIZE
            && raw[pes_off] == 0x00
            && raw[pes_off + 1] == 0x00
            && raw[pes_off + 2] == 0x01
        {
            let sid = raw[pes_off + 3];
            let (pts, _) = crate::m2ts::extract_pes_timestamps(&raw[pes_off..]);
            (Some(sid), pts)
        } else {
            (None, None)
        };

        Some(Self {
            sector_index,
            scr_90khz,
            mux_rate,
            first_stream_id,
            first_pts_90khz,
            raw,
        })
    }
}

#[inline(always)]
fn decode_scr_base(b: &[u8]) -> u64 {
    let hi = ((b[0] as u64) >> 3) & 0x07;
    let mid0 = (b[0] as u64) & 0x03;
    let mid1 = b[1] as u64;
    let mid2 = ((b[2] as u64) >> 3) & 0x1F;
    let lo0 = (b[2] as u64) & 0x03;
    let lo1 = b[3] as u64;
    let lo2 = ((b[4] as u64) >> 3) & 0x1F;
    (hi << 30) | (mid0 << 28) | (mid1 << 20) | (mid2 << 15) | (lo0 << 13) | (lo1 << 5) | lo2
}

/// Zero-copy iterator over 2048-byte MPEG-2 PS VOB sectors.
#[derive(Debug, Clone)]
pub struct VobIter<'a> {
    data: &'a [u8],
    offset: usize,
    sector_index: usize,
    invalid_sectors: usize,
}

impl<'a> VobIter<'a> {
    /// Create a new VOB sector scanner over `data`.
    #[inline]
    pub fn new(data: &'a [u8]) -> Self {
        Self {
            data,
            offset: 0,
            sector_index: 0,
            invalid_sectors: 0,
        }
    }

    /// Number of non-pack or corrupt sectors skipped.
    #[inline(always)]
    pub fn invalid_sectors(&self) -> usize {
        self.invalid_sectors
    }
}

impl<'a> Iterator for VobIter<'a> {
    type Item = VobSector<'a>;

    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        while let Some(chunk) = self.data.get(self.offset..self.offset + DVD_SECTOR_SIZE) {
            let idx = self.sector_index;
            self.offset += DVD_SECTOR_SIZE;
            self.sector_index += 1;
            if let Some(sec) = VobSector::parse(idx, chunk) {
                return Some(sec);
            }
            self.invalid_sectors += 1;
        }
        None
    }
}
