//! C ABI layer exporting all 76 locked `bd_*` symbols matching `libbluray.so.2`.
#![allow(clippy::not_unsafe_ptr_arg_deref)]

use std::ffi::{c_char, c_int, c_uint, c_void, CStr};
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::Path;
use std::ptr;
use std::sync::atomic::{AtomicU32, Ordering};

use opticalrs_core::{parse_clpi, parse_mpls, BlurayDisc, ClpiInfo, MplsPlaylist};

static DEBUG_MASK: AtomicU32 = AtomicU32::new(0);

/// Minimal ABI-compatible `BLURAY_DISC_INFO` layout prefix.
#[repr(C)]
pub struct BlurayDiscInfo {
    pub bluray_detected: u8,
    pub disc_name: *const c_char,
    pub udf_volume_id: *const c_char,
    pub disc_id: [u8; 20],
    pub no_menu_support: u8,
    pub first_play_supported: u8,
    pub top_menu_supported: u8,
    pub num_hdmv_titles: u32,
    pub num_bdj_titles: u32,
    pub num_unsupported_titles: u32,
    pub aacs_detected: u8,
    pub libaacs_detected: u8,
    pub aacs_handled: u8,
    pub bdplus_detected: u8,
    pub libbdplus_detected: u8,
    pub bdplus_handled: u8,
    pub num_titles: u32,
    pub content_exist_3d: u8,
    pub initial_output_mode_preference: u8,
    pub provider_data: [u8; 32],
}

/// Minimal ABI-compatible `BD_EVENT`.
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct BdEvent {
    pub event: u32,
    pub param: u32,
}

/// Minimal ABI-compatible `BLURAY_TITLE_INFO`.
#[repr(C)]
pub struct BlurayTitleInfo {
    pub idx: u32,
    pub playlist: u32,
    pub duration: u64,
    pub clip_count: u32,
    pub angle_count: u8,
    pub chapter_count: u32,
    pub mark_count: u32,
    pub clips: *mut c_void,
    pub chapters: *mut c_void,
    pub marks: *mut c_void,
    pub mvc_base_view_r_flag: u8,
}

/// Opaque Blu-ray session handle.
pub struct Bluray {
    disc: Option<BlurayDisc>,
    disc_info: BlurayDiscInfo,
    current_title: u32,
    current_chapter: u32,
    current_angle: u8,
    current_playitem: usize,
    stream_file: Option<File>,
    stream_offset: u64,
    stream_size: u64,
    psr: [u32; 128],
    gpr: [u32; 4096],
    rate: u32,
    scr: u64,
    events: Vec<BdEvent>,
}

/// Opaque wrapper for parsed MPLS handle.
pub struct MplsHandle {
    pub playlist: MplsPlaylist,
}

/// Opaque wrapper for parsed CLPI handle.
pub struct ClpiHandle {
    pub info: ClpiInfo,
}

impl Bluray {
    fn new_empty() -> Self {
        let mut psr = [0u32; 128];
        psr[0] = 1; // interactive graphics stream
        psr[1] = 1; // primary audio stream
        psr[2] = 0x0FFF_0000; // PG textST stream
        psr[3] = 1; // angle number
        psr[4] = 1; // title number
        psr[5] = 1; // chapter number
        let disc_info = BlurayDiscInfo {
            bluray_detected: 0,
            disc_name: ptr::null(),
            udf_volume_id: ptr::null(),
            disc_id: [0u8; 20],
            no_menu_support: 1,
            first_play_supported: 0,
            top_menu_supported: 0,
            num_hdmv_titles: 0,
            num_bdj_titles: 0,
            num_unsupported_titles: 0,
            aacs_detected: 0,
            libaacs_detected: 0,
            aacs_handled: 0,
            bdplus_detected: 0,
            libbdplus_detected: 0,
            bdplus_handled: 0,
            num_titles: 0,
            content_exist_3d: 0,
            initial_output_mode_preference: 0,
            provider_data: [0u8; 32],
        };
        Self {
            disc: None,
            disc_info,
            current_title: 0,
            current_chapter: 0,
            current_angle: 0,
            current_playitem: 0,
            stream_file: None,
            stream_offset: 0,
            stream_size: 0,
            psr,
            gpr: [0u32; 4096],
            rate: 1,
            scr: 0,
            events: Vec::new(),
        }
    }

    fn open_path(&mut self, path: &str) -> bool {
        let p = Path::new(path);
        match BlurayDisc::open_dir(p) {
            Ok(disc) => {
                let n = disc.titles.len() as u32;
                self.disc_info.bluray_detected = u8::from(disc.has_bdmv);
                self.disc_info.aacs_detected = u8::from(disc.has_aacs);
                self.disc_info.num_hdmv_titles = n;
                self.disc_info.num_titles = n;
                self.disc = Some(disc);
                if n > 0 {
                    let _ = self.select_title(0);
                }
                true
            }
            Err(_) => false,
        }
    }

    fn select_title(&mut self, title_idx: u32) -> bool {
        let Some(ref disc) = self.disc else {
            return false;
        };
        let Some(entry) = disc.titles.get(title_idx as usize) else {
            return false;
        };
        self.current_title = title_idx;
        self.current_chapter = 0;
        self.current_playitem = 0;
        self.stream_offset = 0;
        self.stream_size = entry.total_bytes;
        self.stream_file = entry
            .playlist
            .play_items
            .first()
            .and_then(|pi| File::open(disc.resolve_stream_path(&pi.clip_id)).ok());
        self.psr[4] = title_idx.saturating_add(1);
        self.psr[5] = 1;
        true
    }

    fn seek_byte(&mut self, pos: u64) -> i64 {
        let clamped = pos.min(self.stream_size);
        if let Some(ref mut f) = self.stream_file {
            if f.seek(SeekFrom::Start(clamped)).is_ok() {
                self.stream_offset = clamped;
                return clamped as i64;
            }
        }
        self.stream_offset = clamped;
        clamped as i64
    }

    fn read_bytes(&mut self, buf: &mut [u8]) -> c_int {
        let Some(ref mut f) = self.stream_file else {
            return 0;
        };
        match f.read(buf) {
            Ok(n) => {
                self.stream_offset = self.stream_offset.saturating_add(n as u64);
                n as c_int
            }
            Err(_) => -1,
        }
    }

    fn current_title_entry(&self) -> Option<&opticalrs_core::BlurayTitleEntry> {
        self.disc.as_ref()?.titles.get(self.current_title as usize)
    }
}

#[inline]
unsafe fn cstr_to_str<'a>(p: *const c_char) -> Option<&'a str> {
    if p.is_null() {
        return None;
    }
    CStr::from_ptr(p).to_str().ok()
}

#[inline]
fn guard<R, F: FnOnce() -> R>(default: R, f: F) -> R {
    catch_unwind(AssertUnwindSafe(f)).unwrap_or(default)
}

#[no_mangle]
pub extern "C" fn bd_get_version(major: *mut c_int, minor: *mut c_int, micro: *mut c_int) {
    guard((), || unsafe {
        if !major.is_null() {
            *major = 1;
        }
        if !minor.is_null() {
            *minor = 3;
        }
        if !micro.is_null() {
            *micro = 4;
        }
    });
}

#[no_mangle]
pub extern "C" fn bd_init() -> *mut Bluray {
    guard(ptr::null_mut(), || {
        Box::into_raw(Box::new(Bluray::new_empty()))
    })
}

#[no_mangle]
pub extern "C" fn bd_open(device_path: *const c_char, _keyfile_path: *const c_char) -> *mut Bluray {
    guard(ptr::null_mut(), || {
        let path = unsafe { cstr_to_str(device_path) };
        let Some(p) = path else {
            return ptr::null_mut();
        };
        let mut bd = Box::new(Bluray::new_empty());
        if bd.open_path(p) {
            Box::into_raw(bd)
        } else {
            ptr::null_mut()
        }
    })
}

#[no_mangle]
pub extern "C" fn bd_open_disc(
    bd: *mut Bluray,
    device_path: *const c_char,
    _keyfile_path: *const c_char,
) -> c_int {
    guard(0, || {
        if bd.is_null() {
            return 0;
        }
        let Some(p) = (unsafe { cstr_to_str(device_path) }) else {
            return 0;
        };
        let handle = unsafe { &mut *bd };
        i32::from(handle.open_path(p))
    })
}

#[no_mangle]
pub extern "C" fn bd_open_dir(bd: *mut Bluray, dir: *const c_char) -> c_int {
    bd_open_disc(bd, dir, ptr::null())
}

#[no_mangle]
pub extern "C" fn bd_open_stream(
    bd: *mut Bluray,
    _read_blocks_handle: *mut c_void,
    _read_blocks: *const c_void,
) -> c_int {
    guard(0, || i32::from(!bd.is_null()))
}

#[no_mangle]
pub extern "C" fn bd_open_files(
    bd: *mut Bluray,
    _handle: *mut c_void,
    _dir_open: *const c_void,
    _file_open: *const c_void,
) -> c_int {
    guard(0, || i32::from(!bd.is_null()))
}

#[no_mangle]
pub extern "C" fn bd_open_file_dec(bd: *mut Bluray, path: *const c_char) -> *mut c_void {
    guard(ptr::null_mut(), || {
        let _ = (bd, path);
        ptr::null_mut()
    })
}

#[no_mangle]
pub extern "C" fn bd_close(bd: *mut Bluray) {
    guard((), || {
        if !bd.is_null() {
            unsafe {
                drop(Box::from_raw(bd));
            }
        }
    });
}

#[no_mangle]
pub extern "C" fn bd_get_titles(bd: *mut Bluray, _flags: u8, min_title_length: u32) -> u32 {
    guard(0, || {
        if bd.is_null() {
            return 0;
        }
        let handle = unsafe { &*bd };
        let Some(ref disc) = handle.disc else {
            return 0;
        };
        let min_ticks = (min_title_length as u64).saturating_mul(45_000);
        disc.titles
            .iter()
            .filter(|t| t.playlist.total_duration_45khz() >= min_ticks)
            .count() as u32
    })
}

#[no_mangle]
pub extern "C" fn bd_get_main_title(bd: *mut Bluray) -> c_int {
    guard(-1, || {
        if bd.is_null() {
            return -1;
        }
        let handle = unsafe { &*bd };
        handle
            .disc
            .as_ref()
            .and_then(|d| d.main_title_index())
            .map(|i| i as c_int)
            .unwrap_or(-1)
    })
}

#[no_mangle]
pub extern "C" fn bd_get_title_info(
    bd: *mut Bluray,
    title_idx: u32,
    _angle: c_uint,
) -> *mut BlurayTitleInfo {
    guard(ptr::null_mut(), || {
        if bd.is_null() {
            return ptr::null_mut();
        }
        let handle = unsafe { &*bd };
        let Some(entry) = handle
            .disc
            .as_ref()
            .and_then(|d| d.titles.get(title_idx as usize))
        else {
            return ptr::null_mut();
        };
        let info = BlurayTitleInfo {
            idx: entry.index,
            playlist: entry.playlist_id,
            duration: entry.playlist.total_duration_45khz(),
            clip_count: entry.playlist.play_items.len() as u32,
            angle_count: 1,
            chapter_count: entry.playlist.chapters().len() as u32,
            mark_count: entry.playlist.marks.len() as u32,
            clips: ptr::null_mut(),
            chapters: ptr::null_mut(),
            marks: ptr::null_mut(),
            mvc_base_view_r_flag: 0,
        };
        Box::into_raw(Box::new(info))
    })
}

#[no_mangle]
pub extern "C" fn bd_get_playlist_info(
    bd: *mut Bluray,
    playlist: u32,
    angle: c_uint,
) -> *mut BlurayTitleInfo {
    guard(None, || {
        if bd.is_null() {
            return None;
        }
        let handle = unsafe { &*bd };
        let idx = handle
            .disc
            .as_ref()
            .and_then(|d| d.titles.iter().position(|t| t.playlist_id == playlist))?;
        Some(bd_get_title_info(bd, idx as u32, angle))
    })
    .unwrap_or(ptr::null_mut())
}

#[no_mangle]
pub extern "C" fn bd_free_title_info(title_info: *mut BlurayTitleInfo) {
    guard((), || {
        if !title_info.is_null() {
            unsafe {
                drop(Box::from_raw(title_info));
            }
        }
    });
}

#[no_mangle]
pub extern "C" fn bd_select_title(bd: *mut Bluray, title: u32) -> c_int {
    guard(0, || {
        if bd.is_null() {
            return 0;
        }
        let handle = unsafe { &mut *bd };
        i32::from(handle.select_title(title))
    })
}

#[no_mangle]
pub extern "C" fn bd_select_playlist(bd: *mut Bluray, playlist: u32) -> c_int {
    guard(0, || {
        if bd.is_null() {
            return 0;
        }
        let handle = unsafe { &mut *bd };
        let idx = handle
            .disc
            .as_ref()
            .and_then(|d| d.titles.iter().position(|t| t.playlist_id == playlist));
        match idx {
            Some(i) => i32::from(handle.select_title(i as u32)),
            None => 0,
        }
    })
}

#[no_mangle]
pub extern "C" fn bd_select_angle(bd: *mut Bluray, angle: c_uint) -> c_int {
    guard(0, || {
        if bd.is_null() {
            return 0;
        }
        let handle = unsafe { &mut *bd };
        handle.current_angle = angle as u8;
        handle.psr[3] = angle.saturating_add(1);
        1
    })
}

#[no_mangle]
pub extern "C" fn bd_select_stream(
    bd: *mut Bluray,
    stream_type: u32,
    stream_id: u32,
    _enable_flag: u32,
) -> c_int {
    guard(0, || {
        if bd.is_null() {
            return 0;
        }
        let handle = unsafe { &mut *bd };
        if (stream_type as usize) < handle.psr.len() {
            handle.psr[stream_type as usize] = stream_id;
        }
        1
    })
}

#[no_mangle]
pub extern "C" fn bd_seamless_angle_change(bd: *mut Bluray, angle: c_uint) {
    let _ = bd_select_angle(bd, angle);
}

#[no_mangle]
pub extern "C" fn bd_read(bd: *mut Bluray, buf: *mut u8, len: c_int) -> c_int {
    guard(-1, || {
        if bd.is_null() || buf.is_null() || len <= 0 {
            return -1;
        }
        let handle = unsafe { &mut *bd };
        let slice = unsafe { std::slice::from_raw_parts_mut(buf, len as usize) };
        handle.read_bytes(slice)
    })
}

#[no_mangle]
pub extern "C" fn bd_read_ext(
    bd: *mut Bluray,
    buf: *mut u8,
    len: c_int,
    event: *mut BdEvent,
) -> c_int {
    guard(-1, || {
        if !event.is_null() {
            let _ = bd_get_event(bd, event);
        }
        bd_read(bd, buf, len)
    })
}

#[no_mangle]
pub extern "C" fn bd_read_skip_still(bd: *mut Bluray) -> c_int {
    guard(0, || i32::from(!bd.is_null()))
}

#[no_mangle]
pub extern "C" fn bd_seek(bd: *mut Bluray, pos: u64) -> i64 {
    guard(-1, || {
        if bd.is_null() {
            return -1;
        }
        unsafe { (*bd).seek_byte(pos) }
    })
}

#[no_mangle]
pub extern "C" fn bd_seek_time(bd: *mut Bluray, tick: u64) -> i64 {
    guard(-1, || {
        if bd.is_null() {
            return -1;
        }
        let handle = unsafe { &mut *bd };
        let dur = handle
            .current_title_entry()
            .map(|e| e.playlist.total_duration_45khz())
            .unwrap_or(0);
        if dur == 0 || handle.stream_size == 0 {
            return handle.seek_byte(0);
        }
        let ratio = (tick.min(dur) as f64) / (dur as f64);
        let target = ((handle.stream_size as f64) * ratio) as u64;
        // Align down to 192-byte M2TS packet boundary.
        let aligned = (target / 192) * 192;
        handle.seek_byte(aligned)
    })
}

#[no_mangle]
pub extern "C" fn bd_seek_chapter(bd: *mut Bluray, chapter: c_uint) -> i64 {
    guard(-1, || {
        let pos = bd_chapter_pos(bd, chapter);
        if pos < 0 {
            return -1;
        }
        if !bd.is_null() {
            let handle = unsafe { &mut *bd };
            handle.current_chapter = chapter;
            handle.psr[5] = chapter.saturating_add(1);
        }
        bd_seek(bd, pos as u64)
    })
}

#[no_mangle]
pub extern "C" fn bd_seek_mark(bd: *mut Bluray, mark: c_uint) -> i64 {
    guard(-1, || {
        if bd.is_null() {
            return -1;
        }
        let handle = unsafe { &mut *bd };
        let tick = handle
            .current_title_entry()
            .and_then(|e| e.playlist.marks.get(mark as usize))
            .map(|m| m.mark_time_stamp as u64);
        match tick {
            Some(t) => bd_seek_time(bd, t),
            None => -1,
        }
    })
}

#[no_mangle]
pub extern "C" fn bd_seek_playitem(bd: *mut Bluray, clip_ref: c_uint) -> i64 {
    guard(-1, || {
        if bd.is_null() {
            return -1;
        }
        let handle = unsafe { &mut *bd };
        let count = handle
            .current_title_entry()
            .map(|e| e.playlist.play_items.len())
            .unwrap_or(0);
        if (clip_ref as usize) >= count {
            return -1;
        }
        handle.current_playitem = clip_ref as usize;
        handle.seek_byte(0)
    })
}

#[no_mangle]
pub extern "C" fn bd_chapter_pos(bd: *mut Bluray, chapter: c_uint) -> i64 {
    guard(-1, || {
        if bd.is_null() {
            return -1;
        }
        let handle = unsafe { &*bd };
        let entry = match handle.current_title_entry() {
            Some(e) => e,
            None => return -1,
        };
        let chapters = entry.playlist.chapters();
        let ch = match chapters.get(chapter as usize) {
            Some(c) => c,
            None => return -1,
        };
        let dur = entry.playlist.total_duration_45khz();
        if dur == 0 || handle.stream_size == 0 {
            return 0;
        }
        let ratio = (ch.mark_time_stamp as f64) / (dur as f64);
        let pos = ((handle.stream_size as f64) * ratio) as u64;
        ((pos / 192) * 192) as i64
    })
}

#[no_mangle]
pub extern "C" fn bd_get_title_size(bd: *mut Bluray) -> u64 {
    guard(0, || {
        if bd.is_null() {
            return 0;
        }
        unsafe { (*bd).stream_size }
    })
}

#[no_mangle]
pub extern "C" fn bd_tell(bd: *mut Bluray) -> i64 {
    guard(-1, || {
        if bd.is_null() {
            return -1;
        }
        unsafe { (*bd).stream_offset as i64 }
    })
}

#[no_mangle]
pub extern "C" fn bd_tell_time(bd: *mut Bluray) -> u64 {
    guard(0, || {
        if bd.is_null() {
            return 0;
        }
        let handle = unsafe { &*bd };
        if handle.stream_size == 0 {
            return 0;
        }
        let dur = handle
            .current_title_entry()
            .map(|e| e.playlist.total_duration_45khz())
            .unwrap_or(0);
        let ratio = (handle.stream_offset as f64) / (handle.stream_size as f64);
        ((dur as f64) * ratio) as u64
    })
}

#[no_mangle]
pub extern "C" fn bd_get_current_title(bd: *mut Bluray) -> u32 {
    guard(0, || {
        if bd.is_null() {
            return 0;
        }
        unsafe { (*bd).current_title }
    })
}

#[no_mangle]
pub extern "C" fn bd_get_current_chapter(bd: *mut Bluray) -> c_uint {
    guard(0, || {
        if bd.is_null() {
            return 0;
        }
        unsafe { (*bd).current_chapter }
    })
}

#[no_mangle]
pub extern "C" fn bd_get_current_angle(bd: *mut Bluray) -> c_uint {
    guard(0, || {
        if bd.is_null() {
            return 0;
        }
        unsafe { (*bd).current_angle as c_uint }
    })
}

#[no_mangle]
pub extern "C" fn bd_get_disc_info(bd: *mut Bluray) -> *const BlurayDiscInfo {
    guard(ptr::null(), || {
        if bd.is_null() {
            return ptr::null();
        }
        unsafe { &(*bd).disc_info as *const BlurayDiscInfo }
    })
}

#[no_mangle]
pub extern "C" fn bd_get_event(bd: *mut Bluray, event: *mut BdEvent) -> c_int {
    guard(0, || {
        if bd.is_null() || event.is_null() {
            return 0;
        }
        let handle = unsafe { &mut *bd };
        if let Some(ev) = handle.events.pop() {
            unsafe {
                *event = ev;
            }
            1
        } else {
            unsafe {
                *event = BdEvent::default();
            }
            0
        }
    })
}

#[no_mangle]
pub extern "C" fn bd_event_name(event: u32) -> *const c_char {
    const NONE: &[u8] = b"NONE\0";
    const ERROR: &[u8] = b"ERROR\0";
    const READ_ERROR: &[u8] = b"READ_ERROR\0";
    const ENCRYPTED: &[u8] = b"ENCRYPTED\0";
    const ANGLE: &[u8] = b"ANGLE\0";
    const TITLE: &[u8] = b"TITLE\0";
    const PLAYLIST: &[u8] = b"PLAYLIST\0";
    const PLAYITEM: &[u8] = b"PLAYITEM\0";
    const CHAPTER: &[u8] = b"CHAPTER\0";
    const PLAYMARK: &[u8] = b"PLAYMARK\0";
    const END_OF_TITLE: &[u8] = b"END_OF_TITLE\0";
    const AUDIO_STREAM: &[u8] = b"AUDIO_STREAM\0";
    const IG_STREAM: &[u8] = b"IG_STREAM\0";
    const PG_TEXTST_STREAM: &[u8] = b"PG_TEXTST_STREAM\0";
    const PIP_PG_TEXTST_STREAM: &[u8] = b"PIP_PG_TEXTST_STREAM\0";
    const SECONDARY_AUDIO_STREAM: &[u8] = b"SECONDARY_AUDIO_STREAM\0";
    const UNKNOWN: &[u8] = b"UNKNOWN\0";

    match event {
        0 => NONE.as_ptr().cast(),
        1 => ERROR.as_ptr().cast(),
        2 => READ_ERROR.as_ptr().cast(),
        3 => ENCRYPTED.as_ptr().cast(),
        4 => ANGLE.as_ptr().cast(),
        5 => TITLE.as_ptr().cast(),
        6 => PLAYLIST.as_ptr().cast(),
        7 => PLAYITEM.as_ptr().cast(),
        8 => CHAPTER.as_ptr().cast(),
        9 => PLAYMARK.as_ptr().cast(),
        10 => END_OF_TITLE.as_ptr().cast(),
        11 => AUDIO_STREAM.as_ptr().cast(),
        12 => IG_STREAM.as_ptr().cast(),
        13 => PG_TEXTST_STREAM.as_ptr().cast(),
        14 => PIP_PG_TEXTST_STREAM.as_ptr().cast(),
        15 => SECONDARY_AUDIO_STREAM.as_ptr().cast(),
        _ => UNKNOWN.as_ptr().cast(),
    }
}

#[no_mangle]
pub extern "C" fn bd_read_mpls(path: *const c_char) -> *mut MplsHandle {
    guard(None, || {
        let p = unsafe { cstr_to_str(path) }?;
        let bytes = fs::read(p).ok()?;
        let playlist = parse_mpls(&bytes).ok()?;
        Some(Box::into_raw(Box::new(MplsHandle { playlist })))
    })
    .unwrap_or(ptr::null_mut())
}

#[no_mangle]
pub extern "C" fn bd_free_mpls(handle: *mut MplsHandle) {
    guard((), || {
        if !handle.is_null() {
            unsafe {
                drop(Box::from_raw(handle));
            }
        }
    });
}

#[no_mangle]
pub extern "C" fn bd_read_clpi(path: *const c_char) -> *mut ClpiHandle {
    guard(None, || {
        let p = unsafe { cstr_to_str(path) }?;
        let bytes = fs::read(p).ok()?;
        let info = parse_clpi(&bytes).ok()?;
        Some(Box::into_raw(Box::new(ClpiHandle { info })))
    })
    .unwrap_or(ptr::null_mut())
}

#[no_mangle]
pub extern "C" fn bd_get_clpi(bd: *mut Bluray, clip_ref: c_uint) -> *mut ClpiHandle {
    guard(None, || {
        if bd.is_null() {
            return None;
        }
        let handle = unsafe { &*bd };
        let disc = handle.disc.as_ref()?;
        let entry = disc.titles.get(handle.current_title as usize)?;
        let pi = entry.playlist.play_items.get(clip_ref as usize)?;
        let info = disc.read_clpi(&pi.clip_id).ok()?;
        Some(Box::into_raw(Box::new(ClpiHandle { info })))
    })
    .unwrap_or(ptr::null_mut())
}

#[no_mangle]
pub extern "C" fn bd_free_clpi(handle: *mut ClpiHandle) {
    guard((), || {
        if !handle.is_null() {
            unsafe {
                drop(Box::from_raw(handle));
            }
        }
    });
}

#[no_mangle]
pub extern "C" fn bd_read_file(
    bd: *mut Bluray,
    path: *const c_char,
    data: *mut *mut c_void,
    size: *mut i64,
) -> c_int {
    guard(0, || {
        if bd.is_null() || path.is_null() || data.is_null() || size.is_null() {
            return 0;
        }
        let handle = unsafe { &*bd };
        let Some(ref disc) = handle.disc else {
            return 0;
        };
        let Some(rel) = (unsafe { cstr_to_str(path) }) else {
            return 0;
        };
        let clean = rel.trim_start_matches('/');
        if clean.contains("..") {
            return 0;
        }
        let Ok(bytes) = fs::read(disc.root.join(clean)) else {
            return 0;
        };
        let len = bytes.len();
        let boxed = bytes.into_boxed_slice();
        let ptr = Box::into_raw(boxed) as *mut c_void;
        unsafe {
            *data = ptr;
            *size = len as i64;
        }
        1
    })
}

#[no_mangle]
pub extern "C" fn bd_psr_read(bd: *mut Bluray, reg: c_int) -> u32 {
    guard(0, || {
        if bd.is_null() || reg < 0 {
            return 0;
        }
        unsafe { (*bd).psr.get(reg as usize).copied().unwrap_or(0) }
    })
}

#[no_mangle]
pub extern "C" fn bd_psr_write(bd: *mut Bluray, reg: c_int, val: u32) -> c_int {
    guard(-1, || {
        if bd.is_null() || reg < 0 {
            return -1;
        }
        let handle = unsafe { &mut *bd };
        if let Some(slot) = handle.psr.get_mut(reg as usize) {
            *slot = val;
            0
        } else {
            -1
        }
    })
}

#[no_mangle]
pub extern "C" fn bd_gpr_read(bd: *mut Bluray, reg: c_int) -> u32 {
    guard(0, || {
        if bd.is_null() || reg < 0 {
            return 0;
        }
        unsafe { (*bd).gpr.get(reg as usize).copied().unwrap_or(0) }
    })
}

#[no_mangle]
pub extern "C" fn bd_gpr_write(bd: *mut Bluray, reg: c_int, val: u32) -> c_int {
    guard(-1, || {
        if bd.is_null() || reg < 0 {
            return -1;
        }
        let handle = unsafe { &mut *bd };
        if let Some(slot) = handle.gpr.get_mut(reg as usize) {
            *slot = val;
            0
        } else {
            -1
        }
    })
}

#[no_mangle]
pub extern "C" fn bd_psr_register_cb(
    _bd: *mut Bluray,
    _callback: *const c_void,
    _cb_handle: *mut c_void,
) {
}

#[no_mangle]
pub extern "C" fn bd_psr_unregister_cb(
    _bd: *mut Bluray,
    _callback: *const c_void,
    _cb_handle: *mut c_void,
) {
}

#[no_mangle]
pub extern "C" fn bd_set_debug_mask(mask: u32) {
    DEBUG_MASK.store(mask, Ordering::Relaxed);
}

#[no_mangle]
pub extern "C" fn bd_get_debug_mask() -> u32 {
    DEBUG_MASK.load(Ordering::Relaxed)
}

#[no_mangle]
pub extern "C" fn bd_set_debug_handler(_handler: *const c_void) {}

#[no_mangle]
pub extern "C" fn bd_set_player_setting(bd: *mut Bluray, idx: u32, value: u32) -> c_int {
    bd_psr_write(bd, idx as c_int, value)
}

#[no_mangle]
pub extern "C" fn bd_set_player_setting_str(
    _bd: *mut Bluray,
    _idx: u32,
    _value: *const c_char,
) -> c_int {
    0
}

#[no_mangle]
pub extern "C" fn bd_set_rate(bd: *mut Bluray, rate: u32) -> c_int {
    guard(0, || {
        if bd.is_null() {
            return 0;
        }
        unsafe {
            (*bd).rate = rate;
        }
        1
    })
}

#[no_mangle]
pub extern "C" fn bd_set_scr(bd: *mut Bluray, pts: i64) {
    guard((), || {
        if !bd.is_null() && pts >= 0 {
            unsafe {
                (*bd).scr = pts as u64;
            }
        }
    });
}

#[no_mangle]
pub extern "C" fn bd_refcnt_inc(obj: *const c_void) -> *const c_void {
    obj
}

#[no_mangle]
pub extern "C" fn bd_refcnt_dec(_obj: *const c_void) {}

#[no_mangle]
pub extern "C" fn bd_play(bd: *mut Bluray) -> c_int {
    guard(0, || i32::from(!bd.is_null()))
}

#[no_mangle]
pub extern "C" fn bd_play_title(bd: *mut Bluray, title: c_uint) -> c_int {
    bd_select_title(bd, title)
}

#[no_mangle]
pub extern "C" fn bd_menu_call(_bd: *mut Bluray, _pts: i64) -> c_int {
    0
}

#[no_mangle]
pub extern "C" fn bd_mouse_select(_bd: *mut Bluray, _pts: i64, _x: u16, _y: u16) -> c_int {
    0
}

#[no_mangle]
pub extern "C" fn bd_user_input(_bd: *mut Bluray, _pts: i64, _key: u32) -> c_int {
    0
}

#[no_mangle]
pub extern "C" fn bd_get_meta(_bd: *mut Bluray) -> *const c_void {
    ptr::null()
}

#[no_mangle]
pub extern "C" fn bd_get_meta_file(
    _bd: *mut Bluray,
    _file_name: *const c_char,
    _data: *mut *mut c_void,
    _size: *mut i64,
) -> c_int {
    0
}

#[no_mangle]
pub extern "C" fn bd_get_sound_effect(
    _bd: *mut Bluray,
    _sound_id: c_uint,
    _data: *mut c_void,
) -> c_int {
    0
}

#[no_mangle]
pub extern "C" fn bd_read_bdjo(_path: *const c_char) -> *mut c_void {
    ptr::null_mut()
}

#[no_mangle]
pub extern "C" fn bd_free_bdjo(_bdjo: *mut c_void) {}

#[no_mangle]
pub extern "C" fn bd_read_mobj(_path: *const c_char) -> *mut c_void {
    ptr::null_mut()
}

#[no_mangle]
pub extern "C" fn bd_free_mobj(_mobj: *mut c_void) {}

#[no_mangle]
pub extern "C" fn bd_register_dir(_bd: *mut Bluray, _dir_open: *const c_void) {}

#[no_mangle]
pub extern "C" fn bd_register_file(_bd: *mut Bluray, _file_open: *const c_void) {}

#[no_mangle]
pub extern "C" fn bd_register_overlay_proc(
    _bd: *mut Bluray,
    _handle: *mut c_void,
    _func: *const c_void,
) {
}

#[no_mangle]
pub extern "C" fn bd_register_argb_overlay_proc(
    _bd: *mut Bluray,
    _handle: *mut c_void,
    _func: *const c_void,
    _buf: *mut c_void,
) {
}

#[no_mangle]
pub extern "C" fn bd_start_bdj(_bd: *mut Bluray, _start_object: *const c_char) -> c_int {
    0
}

#[no_mangle]
pub extern "C" fn bd_stop_bdj(_bd: *mut Bluray) {}
