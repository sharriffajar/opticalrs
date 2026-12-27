//! Blu-ray MPLS playlist parser (`MPLS0100` / `MPLS0200` / `MPLS0300`).

use crate::be::{trim_ascii_field, BeCursor};
use crate::error::{OpticalError, Result};

/// Maximum accepted counts to prevent memory exhaustion on malformed inputs.
const MAX_PLAY_ITEMS: usize = 4096;
const MAX_SUB_PATHS: usize = 1024;
const MAX_MARKS: usize = 8192;
const MAX_STREAMS_PER_CATEGORY: usize = 256;

/// Blu-ray playlist stream category within the STN table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StreamCategory {
    Video,
    Audio,
    PresentationGraphics,
    InteractiveGraphics,
    SecondaryAudio,
    SecondaryVideo,
    PipPresentationGraphics,
}

/// Stream entry parsed from a PlayItem STN table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MplsStream {
    pub category: StreamCategory,
    pub stream_type: u8,
    pub pid: u16,
    pub sub_path_id: u8,
    pub sub_clip_id: u8,
    pub coding_type: u8,
    pub format: u8,
    pub rate: u8,
    pub lang: [u8; 3],
}

impl MplsStream {
    /// Return the 3-letter ISO 639-2 language code as ASCII string, if valid.
    pub fn lang_str(&self) -> &str {
        core::str::from_utf8(&self.lang).unwrap_or("und")
    }
}

/// Additional angle entry in a multi-angle PlayItem.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MplsAngle {
    pub clip_id: String,
    pub codec_id: String,
    pub stc_id: u8,
}

/// PlayItem entry inside an MPLS PlayList.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlayItem {
    pub clip_id: String,
    pub codec_id: String,
    pub is_multi_angle: bool,
    pub connection_condition: u8,
    pub ref_to_stc_id: u8,
    /// IN time in 45 kHz ticks.
    pub in_time: u32,
    /// OUT time in 45 kHz ticks.
    pub out_time: u32,
    pub uo_mask: u64,
    pub random_access_flag: bool,
    pub still_mode: u8,
    pub still_time: u16,
    pub angles: Vec<MplsAngle>,
    pub streams: Vec<MplsStream>,
}

impl PlayItem {
    /// Duration of this PlayItem in 45 kHz ticks.
    #[inline]
    pub fn duration_45khz(&self) -> u32 {
        self.out_time.saturating_sub(self.in_time)
    }
}

/// SubPlayItem inside a SubPath.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubPlayItem {
    pub clip_id: String,
    pub codec_id: String,
    pub connection_condition: u8,
    pub is_multi_clip: bool,
    pub ref_to_stc_id: u8,
    pub in_time: u32,
    pub out_time: u32,
    pub sync_play_item_id: u16,
    pub sync_start_pts: u32,
}

/// SubPath entry inside an MPLS PlayList.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubPath {
    pub sub_path_type: u8,
    pub is_repeat: bool,
    pub sub_play_items: Vec<SubPlayItem>,
}

/// AppInfoPlayList metadata block.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppInfoPlayList {
    pub playback_type: u8,
    pub playback_count: u16,
    pub uo_mask: u64,
    pub random_access_flag: bool,
    pub audio_mix_flag: bool,
    pub lossless_bypass_flag: bool,
}

/// Chapter or link mark inside PlayListMark.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlayListMark {
    pub mark_type: u8,
    pub ref_to_play_item_id: u16,
    /// Mark timestamp in 45 kHz ticks.
    pub mark_time_stamp: u32,
    pub entry_es_pid: u16,
    pub duration: u32,
}

/// Complete parsed Blu-ray MPLS playlist.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MplsPlaylist {
    pub version: [u8; 4],
    pub app_info: AppInfoPlayList,
    pub play_items: Vec<PlayItem>,
    pub sub_paths: Vec<SubPath>,
    pub marks: Vec<PlayListMark>,
    /// True if extension data was present and passed bounds validation.
    pub has_extension_data: bool,
    pub extension_data_len: u32,
}

impl MplsPlaylist {
    /// Total duration of all PlayItems in 45 kHz ticks.
    pub fn total_duration_45khz(&self) -> u64 {
        self.play_items
            .iter()
            .map(|pi| pi.duration_45khz() as u64)
            .sum()
    }

    /// Total duration in milliseconds.
    pub fn total_duration_ms(&self) -> u64 {
        self.total_duration_45khz() / 45
    }

    /// Return all chapter entry marks (`mark_type == 1`).
    pub fn chapters(&self) -> Vec<&PlayListMark> {
        self.marks.iter().filter(|m| m.mark_type == 1).collect()
    }

    /// Version string (e.g. `"0200"`).
    pub fn version_str(&self) -> &str {
        core::str::from_utf8(&self.version).unwrap_or("????")
    }
}

/// Parse a Blu-ray MPLS file from bytes.
pub fn parse_mpls(data: &[u8]) -> Result<MplsPlaylist> {
    let mut cur = BeCursor::new(data, "mpls");
    let magic = cur.read_array::<4>()?;
    if &magic != b"MPLS" {
        return Err(OpticalError::InvalidMagic {
            context: "mpls",
            expected: "MPLS",
            found: magic,
        });
    }
    let version = cur.read_array::<4>()?;
    if !matches!(&version, b"0100" | b"0200" | b"0300") {
        return Err(OpticalError::UnsupportedVersion {
            context: "mpls",
            version,
        });
    }

    let playlist_start = cur.read_u32()? as usize;
    let mark_start = cur.read_u32()? as usize;
    let ext_start = cur.read_u32()? as usize;
    cur.skip(20)?; // reserved

    // AppInfoPlayList immediately follows the 40-byte header.
    let app_info_len = cur.read_u32()? as usize;
    let app_info_start = cur.pos();
    let app_info_end =
        app_info_start
            .checked_add(app_info_len)
            .ok_or(OpticalError::OutOfBounds {
                context: "mpls.app_info",
                offset: app_info_start,
                len: app_info_len,
                total: data.len(),
            })?;
    if app_info_end > data.len() || app_info_len < 14 {
        return Err(OpticalError::OutOfBounds {
            context: "mpls.app_info",
            offset: app_info_start,
            len: app_info_len,
            total: data.len(),
        });
    }
    let _reserved = cur.read_u8()?;
    let playback_type = cur.read_u8()?;
    let playback_count = cur.read_u16()?;
    let uo_mask = cur.read_u64()?;
    let flags = cur.read_u16()?;
    let app_info = AppInfoPlayList {
        playback_type,
        playback_count: if matches!(playback_type, 2 | 3) {
            playback_count
        } else {
            0
        },
        uo_mask,
        random_access_flag: (flags & 0x8000) != 0,
        audio_mix_flag: (flags & 0x4000) != 0,
        lossless_bypass_flag: (flags & 0x2000) != 0,
    };

    // PlayList section.
    if playlist_start < 40 || playlist_start >= data.len() {
        return Err(OpticalError::OutOfBounds {
            context: "mpls.playlist",
            offset: playlist_start,
            len: 10,
            total: data.len(),
        });
    }
    let mut pl_cur = BeCursor::at(data, playlist_start, "mpls.playlist")?;
    let pl_len = pl_cur.read_u32()? as usize;
    let pl_end = pl_cur
        .pos()
        .checked_add(pl_len)
        .ok_or(OpticalError::OutOfBounds {
            context: "mpls.playlist",
            offset: pl_cur.pos(),
            len: pl_len,
            total: data.len(),
        })?;
    if pl_end > data.len() || pl_len < 6 {
        return Err(OpticalError::OutOfBounds {
            context: "mpls.playlist",
            offset: pl_cur.pos(),
            len: pl_len,
            total: data.len(),
        });
    }
    let _pl_reserved = pl_cur.read_u16()?;
    let num_play_items = pl_cur.read_u16()? as usize;
    let num_sub_paths = pl_cur.read_u16()? as usize;
    if num_play_items > MAX_PLAY_ITEMS || num_sub_paths > MAX_SUB_PATHS {
        return Err(OpticalError::InvalidData {
            context: "mpls.playlist",
            detail: "item or subpath count exceeds safety cap",
        });
    }

    let mut play_items = Vec::with_capacity(num_play_items);
    for _ in 0..num_play_items {
        play_items.push(parse_play_item(&mut pl_cur, pl_end)?);
    }

    let mut sub_paths = Vec::with_capacity(num_sub_paths);
    for _ in 0..num_sub_paths {
        sub_paths.push(parse_sub_path(&mut pl_cur, pl_end)?);
    }

    // PlayListMark section.
    let mut marks = Vec::new();
    if mark_start != 0 {
        if mark_start >= data.len() {
            return Err(OpticalError::OutOfBounds {
                context: "mpls.marks",
                offset: mark_start,
                len: 6,
                total: data.len(),
            });
        }
        let mut mk_cur = BeCursor::at(data, mark_start, "mpls.marks")?;
        let mk_len = mk_cur.read_u32()? as usize;
        let mk_end = mk_cur
            .pos()
            .checked_add(mk_len)
            .ok_or(OpticalError::OutOfBounds {
                context: "mpls.marks",
                offset: mk_cur.pos(),
                len: mk_len,
                total: data.len(),
            })?;
        if mk_end > data.len() || mk_len < 2 {
            return Err(OpticalError::OutOfBounds {
                context: "mpls.marks",
                offset: mk_cur.pos(),
                len: mk_len,
                total: data.len(),
            });
        }
        let num_marks = mk_cur.read_u16()? as usize;
        if num_marks > MAX_MARKS {
            return Err(OpticalError::InvalidData {
                context: "mpls.marks",
                detail: "mark count exceeds safety cap",
            });
        }
        marks.reserve(num_marks);
        for _ in 0..num_marks {
            if mk_cur.pos() + 14 > mk_end {
                return Err(OpticalError::UnexpectedEof {
                    context: "mpls.marks",
                    offset: mk_cur.pos(),
                    needed: 14,
                    available: mk_end.saturating_sub(mk_cur.pos()),
                });
            }
            let _res = mk_cur.read_u8()?;
            let mark_type = mk_cur.read_u8()?;
            let ref_to_play_item_id = mk_cur.read_u16()?;
            let mark_time_stamp = mk_cur.read_u32()?;
            let entry_es_pid = mk_cur.read_u16()?;
            let duration = mk_cur.read_u32()?;
            marks.push(PlayListMark {
                mark_type,
                ref_to_play_item_id,
                mark_time_stamp,
                entry_es_pid,
                duration,
            });
        }
    }

    // ExtensionData bounds check.
    let (has_extension_data, extension_data_len) = if ext_start != 0 {
        let mut ext_cur = BeCursor::at(data, ext_start, "mpls.ext_data")?;
        let ext_len = ext_cur.read_u32()?;
        let ext_end =
            ext_cur
                .pos()
                .checked_add(ext_len as usize)
                .ok_or(OpticalError::OutOfBounds {
                    context: "mpls.ext_data",
                    offset: ext_cur.pos(),
                    len: ext_len as usize,
                    total: data.len(),
                })?;
        if ext_end > data.len() {
            return Err(OpticalError::OutOfBounds {
                context: "mpls.ext_data",
                offset: ext_cur.pos(),
                len: ext_len as usize,
                total: data.len(),
            });
        }
        (true, ext_len)
    } else {
        (false, 0)
    };

    Ok(MplsPlaylist {
        version,
        app_info,
        play_items,
        sub_paths,
        marks,
        has_extension_data,
        extension_data_len,
    })
}

fn parse_play_item(cur: &mut BeCursor<'_>, section_end: usize) -> Result<PlayItem> {
    let item_len = cur.read_u16()? as usize;
    let item_start = cur.pos();
    let item_end = item_start
        .checked_add(item_len)
        .ok_or(OpticalError::OutOfBounds {
            context: "mpls.play_item",
            offset: item_start,
            len: item_len,
            total: section_end,
        })?;
    if item_end > section_end || item_len < 32 {
        return Err(OpticalError::OutOfBounds {
            context: "mpls.play_item",
            offset: item_start,
            len: item_len,
            total: section_end,
        });
    }

    let clip_id = cur.read_ascii(5)?;
    let codec_id = cur.read_ascii(4)?;
    let flags = cur.read_u16()?;
    let is_multi_angle = (flags & 0x0010) != 0;
    let connection_condition = (flags & 0x000F) as u8;
    let ref_to_stc_id = cur.read_u8()?;
    let in_time = cur.read_u32()?;
    let out_time = cur.read_u32()?;
    let uo_mask = cur.read_u64()?;
    let ra_flags = cur.read_u8()?;
    let random_access_flag = (ra_flags & 0x80) != 0;
    let still_mode = cur.read_u8()?;
    let still_time = cur.read_u16()?;

    let mut angles = Vec::new();
    if is_multi_angle && cur.pos() + 2 <= item_end {
        let angle_count = cur.read_u8()? as usize;
        let _angle_flags = cur.read_u8()?;
        let extra = angle_count.saturating_sub(1);
        for _ in 0..extra {
            if cur.pos() + 10 > item_end {
                break;
            }
            let a_clip = cur.read_ascii(5)?;
            let a_codec = cur.read_ascii(4)?;
            let a_stc = cur.read_u8()?;
            angles.push(MplsAngle {
                clip_id: a_clip,
                codec_id: a_codec,
                stc_id: a_stc,
            });
        }
    }

    let streams = if cur.pos() + 2 <= item_end {
        parse_stn_table(cur, item_end)?
    } else {
        Vec::new()
    };

    cur.seek(item_end)?;
    Ok(PlayItem {
        clip_id,
        codec_id,
        is_multi_angle,
        connection_condition,
        ref_to_stc_id,
        in_time,
        out_time,
        uo_mask,
        random_access_flag,
        still_mode,
        still_time,
        angles,
        streams,
    })
}

fn parse_stn_table(cur: &mut BeCursor<'_>, item_end: usize) -> Result<Vec<MplsStream>> {
    let stn_len = cur.read_u16()? as usize;
    if stn_len == 0 {
        return Ok(Vec::new());
    }
    let stn_start = cur.pos();
    let stn_end = stn_start
        .checked_add(stn_len)
        .ok_or(OpticalError::OutOfBounds {
            context: "mpls.stn",
            offset: stn_start,
            len: stn_len,
            total: item_end,
        })?;
    if stn_end > item_end || stn_len < 14 {
        return Err(OpticalError::OutOfBounds {
            context: "mpls.stn",
            offset: stn_start,
            len: stn_len,
            total: item_end,
        });
    }

    let _reserved = cur.read_u16()?;
    let num_video = cur.read_u8()? as usize;
    let num_audio = cur.read_u8()? as usize;
    let num_pg = cur.read_u8()? as usize;
    let num_ig = cur.read_u8()? as usize;
    let num_sec_audio = cur.read_u8()? as usize;
    let num_sec_video = cur.read_u8()? as usize;
    let num_pip_pg = cur.read_u8()? as usize;
    cur.skip(5)?; // reserved / num_dv

    let mut streams = Vec::new();
    let categories = [
        (StreamCategory::Video, num_video),
        (StreamCategory::Audio, num_audio),
        (StreamCategory::PresentationGraphics, num_pg),
        (StreamCategory::InteractiveGraphics, num_ig),
        (StreamCategory::SecondaryAudio, num_sec_audio),
        (StreamCategory::SecondaryVideo, num_sec_video),
        (StreamCategory::PipPresentationGraphics, num_pip_pg),
    ];

    for (category, count) in categories {
        if count > MAX_STREAMS_PER_CATEGORY {
            return Err(OpticalError::InvalidData {
                context: "mpls.stn",
                detail: "stream count exceeds safety cap",
            });
        }
        for _ in 0..count {
            if cur.pos() + 2 > stn_end {
                break;
            }
            let entry_len = cur.read_u8()? as usize;
            let entry_end = cur.pos().checked_add(entry_len).unwrap_or(stn_end + 1);
            if entry_end > stn_end {
                return Err(OpticalError::OutOfBounds {
                    context: "mpls.stn.entry",
                    offset: cur.pos(),
                    len: entry_len,
                    total: stn_end,
                });
            }
            let entry_bytes = cur.take(entry_len)?;
            let (stream_type, pid, sub_path_id, sub_clip_id) = parse_stream_entry(entry_bytes);

            if cur.pos() >= stn_end {
                break;
            }
            let attr_len = cur.read_u8()? as usize;
            let attr_end = cur.pos().checked_add(attr_len).unwrap_or(stn_end + 1);
            if attr_end > stn_end {
                return Err(OpticalError::OutOfBounds {
                    context: "mpls.stn.attr",
                    offset: cur.pos(),
                    len: attr_len,
                    total: stn_end,
                });
            }
            let attr_bytes = cur.take(attr_len)?;
            let (coding_type, format, rate, lang) = parse_stream_attrs(attr_bytes);

            streams.push(MplsStream {
                category,
                stream_type,
                pid,
                sub_path_id,
                sub_clip_id,
                coding_type,
                format,
                rate,
                lang,
            });
        }
    }

    cur.seek(stn_end)?;
    Ok(streams)
}

fn parse_stream_entry(bytes: &[u8]) -> (u8, u16, u8, u8) {
    if bytes.is_empty() {
        return (0, 0, 0, 0);
    }
    let stream_type = bytes[0];
    match stream_type {
        1 if bytes.len() >= 3 => (stream_type, u16::from_be_bytes([bytes[1], bytes[2]]), 0, 0),
        2 if bytes.len() >= 5 => (
            stream_type,
            u16::from_be_bytes([bytes[3], bytes[4]]),
            bytes[1],
            bytes[2],
        ),
        3 | 4 if bytes.len() >= 4 => (
            stream_type,
            u16::from_be_bytes([bytes[2], bytes[3]]),
            bytes[1],
            0,
        ),
        _ => (stream_type, 0, 0, 0),
    }
}

fn parse_stream_attrs(bytes: &[u8]) -> (u8, u8, u8, [u8; 3]) {
    let mut lang = *b"und";
    if bytes.is_empty() {
        return (0, 0, 0, lang);
    }
    let coding_type = bytes[0];
    let (format, rate, lang_offset) = match coding_type {
        // Video
        0x01 | 0x02 | 0x1B | 0x20 | 0x24 | 0xEA => {
            let b = bytes.get(1).copied().unwrap_or(0);
            ((b >> 4) & 0x0F, b & 0x0F, None)
        }
        // Audio
        0x03 | 0x04 | 0x80..=0x86 | 0xA1 | 0xA2 => {
            let b = bytes.get(1).copied().unwrap_or(0);
            ((b >> 4) & 0x0F, b & 0x0F, Some(2))
        }
        // PG / IG / TextST
        0x90 | 0x91 => (0, 0, Some(1)),
        0x92 => (0, 0, Some(2)),
        _ => (0, 0, None),
    };
    if let Some(off) = lang_offset {
        if let Some(l) = bytes.get(off..off + 3) {
            if l.iter().all(|c| c.is_ascii_graphic()) {
                lang = [l[0], l[1], l[2]];
            }
        }
    }
    (coding_type, format, rate, lang)
}

fn parse_sub_path(cur: &mut BeCursor<'_>, section_end: usize) -> Result<SubPath> {
    let sp_len = cur.read_u32()? as usize;
    let sp_start = cur.pos();
    let sp_end = sp_start
        .checked_add(sp_len)
        .ok_or(OpticalError::OutOfBounds {
            context: "mpls.sub_path",
            offset: sp_start,
            len: sp_len,
            total: section_end,
        })?;
    if sp_end > section_end || sp_len < 6 {
        return Err(OpticalError::OutOfBounds {
            context: "mpls.sub_path",
            offset: sp_start,
            len: sp_len,
            total: section_end,
        });
    }
    let _res0 = cur.read_u8()?;
    let sub_path_type = cur.read_u8()?;
    let flags = cur.read_u16()?;
    let is_repeat = (flags & 0x0001) != 0;
    let _res1 = cur.read_u8()?;
    let num_items = cur.read_u8()? as usize;

    let mut sub_play_items = Vec::with_capacity(num_items);
    for _ in 0..num_items {
        if cur.pos() + 2 > sp_end {
            break;
        }
        let spi_len = cur.read_u16()? as usize;
        let spi_start = cur.pos();
        let spi_end = spi_start.checked_add(spi_len).unwrap_or(sp_end + 1);
        if spi_end > sp_end || spi_len < 22 {
            return Err(OpticalError::OutOfBounds {
                context: "mpls.sub_play_item",
                offset: spi_start,
                len: spi_len,
                total: sp_end,
            });
        }
        let clip_bytes = cur.take(5)?;
        let clip_id = trim_ascii_field(clip_bytes);
        let codec_bytes = cur.take(4)?;
        let codec_id = trim_ascii_field(codec_bytes);
        let spi_flags = cur.read_u32()?;
        let connection_condition = ((spi_flags >> 1) & 0x0F) as u8;
        let is_multi_clip = (spi_flags & 0x01) != 0;
        let ref_to_stc_id = cur.read_u8()?;
        let in_time = cur.read_u32()?;
        let out_time = cur.read_u32()?;
        let (sync_play_item_id, sync_start_pts) = if cur.pos() + 6 <= spi_end {
            (cur.read_u16()?, cur.read_u32()?)
        } else {
            (0, 0)
        };
        cur.seek(spi_end)?;
        sub_play_items.push(SubPlayItem {
            clip_id,
            codec_id,
            connection_condition,
            is_multi_clip,
            ref_to_stc_id,
            in_time,
            out_time,
            sync_play_item_id,
            sync_start_pts,
        });
    }

    cur.seek(sp_end)?;
    Ok(SubPath {
        sub_path_type,
        is_repeat,
        sub_play_items,
    })
}
