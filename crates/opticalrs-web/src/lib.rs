//! Tiny zero-dependency `wasm32-unknown-unknown` Optical Disc Inspector bridge.

use std::sync::Mutex;

use opticalrs_core::{parse_clpi, parse_dvd_ifo, parse_iso, parse_mpls, scan_m2ts};

static INPUT_BUF: Mutex<Vec<u8>> = Mutex::new(Vec::new());
static OUTPUT_BUF: Mutex<Vec<u8>> = Mutex::new(Vec::new());

/// Reset the shared input buffer to `len` zeroed bytes and return its pointer.
#[no_mangle]
pub extern "C" fn optical_alloc_input(len: usize) -> *mut u8 {
    let mut guard = INPUT_BUF.lock().unwrap_or_else(|e| e.into_inner());
    guard.clear();
    guard.resize(len.min(16 * 1024 * 1024), 0);
    guard.as_mut_ptr()
}

/// Return pointer to the last JSON summary output.
#[no_mangle]
pub extern "C" fn optical_output_ptr() -> *const u8 {
    let guard = OUTPUT_BUF.lock().unwrap_or_else(|e| e.into_inner());
    guard.as_ptr()
}

/// Return length in bytes of the last JSON summary output.
#[no_mangle]
pub extern "C" fn optical_output_len() -> usize {
    let guard = OUTPUT_BUF.lock().unwrap_or_else(|e| e.into_inner());
    guard.len()
}

fn set_output(s: String) -> usize {
    let mut out = OUTPUT_BUF.lock().unwrap_or_else(|e| e.into_inner());
    out.clear();
    out.extend_from_slice(s.as_bytes());
    out.len()
}

/// Inspect the uploaded buffer as MPLS, CLPI, DVD IFO, ISO9660/UDF, or M2TS.
/// Returns the output JSON byte length.
#[no_mangle]
pub extern "C" fn optical_inspect(mode: u32) -> usize {
    let input = INPUT_BUF.lock().unwrap_or_else(|e| e.into_inner());
    let data = input.as_slice();
    let json = match mode {
        // MPLS
        1 => match parse_mpls(data) {
            Ok(pl) => {
                let items: Vec<String> = pl
                    .play_items
                    .iter()
                    .map(|pi| {
                        let streams: Vec<String> = pi
                            .streams
                            .iter()
                            .map(|s| {
                                format!(
                                    r#"{{"cat":"{:?}","pid":"0x{:04X}","coding":"0x{:02X}","lang":"{}"}}"#,
                                    s.category,
                                    s.pid,
                                    s.coding_type,
                                    s.lang_str()
                                )
                            })
                            .collect();
                        format!(
                            r#"{{"clip":"{}","codec":"{}","in":{},"out":{},"streams":[{}]}}"#,
                            pi.clip_id,
                            pi.codec_id,
                            pi.in_time,
                            pi.out_time,
                            streams.join(",")
                        )
                    })
                    .collect();
                let marks: Vec<String> = pl
                    .marks
                    .iter()
                    .map(|m| {
                        format!(
                            r#"{{"type":{},"item":{},"ts":{}}}"#,
                            m.mark_type, m.ref_to_play_item_id, m.mark_time_stamp
                        )
                    })
                    .collect();
                format!(
                    r#"{{"ok":true,"format":"MPLS{}","duration_ms":{},"play_items":[{}],"marks":[{}]}}"#,
                    pl.version_str(),
                    pl.total_duration_ms(),
                    items.join(","),
                    marks.join(",")
                )
            }
            Err(e) => format!(r#"{{"ok":false,"error":"{e}"}}"#),
        },
        // CLPI
        2 => match parse_clpi(data) {
            Ok(cl) => {
                let maps: Vec<String> = cl
                    .ep_maps
                    .iter()
                    .map(|m| {
                        let pts_list: Vec<String> = m
                            .points
                            .iter()
                            .take(64)
                            .map(|p| {
                                format!(
                                    r#"{{"pts":{},"spn":{},"angle":{}}}"#,
                                    p.pts_45khz, p.spn, p.is_angle_change
                                )
                            })
                            .collect();
                        format!(
                            r#"{{"pid":"0x{:04X}","points":[{}]}}"#,
                            m.pid,
                            pts_list.join(",")
                        )
                    })
                    .collect();
                format!(
                    r#"{{"ok":true,"format":"CLPI{}","packets":{},"ep_maps":[{}]}}"#,
                    cl.version_str(),
                    cl.clip_info.num_source_packets,
                    maps.join(",")
                )
            }
            Err(e) => format!(r#"{{"ok":false,"error":"{e}"}}"#),
        },
        // DVD IFO
        3 => match parse_dvd_ifo(data) {
            Ok(ifo) => {
                let pgcs: Vec<String> = ifo
                    .pgcs
                    .iter()
                    .map(|p| {
                        format!(
                            r#"{{"pgc":{},"programs":{},"cells":{},"duration_s":{}}}"#,
                            p.pgc_index,
                            p.num_programs,
                            p.num_cells,
                            p.playback_time.total_seconds()
                        )
                    })
                    .collect();
                format!(
                    r#"{{"ok":true,"format":"DVD-{:?}","audio_streams":{},"subpic_streams":{},"pgcs":[{}]}}"#,
                    ifo.kind,
                    ifo.audio_attrs.len(),
                    ifo.subpic_attrs.len(),
                    pgcs.join(",")
                )
            }
            Err(e) => format!(r#"{{"ok":false,"error":"{e}"}}"#),
        },
        // ISO9660 / UDF
        4 => match parse_iso(data) {
            Ok(iso) => {
                let vol = iso.pvd.as_ref().map(|p| p.volume_id.as_str()).unwrap_or("");
                format!(
                    r#"{{"ok":true,"format":"ISO9660","volume":"{}","udf":"{:?}","root_entries":{}}}"#,
                    vol,
                    iso.udf_revision,
                    iso.root_entries.len()
                )
            }
            Err(e) => format!(r#"{{"ok":false,"error":"{e}"}}"#),
        },
        // M2TS
        5 => {
            let st = scan_m2ts(data);
            format!(
                r#"{{"ok":true,"format":"M2TS","packets":{},"invalid":{},"pids":{:?}}}"#,
                st.total_packets, st.invalid_packets, st.unique_pids
            )
        }
        _ => r#"{"ok":false,"error":"unknown mode"}"#.to_string(),
    };
    set_output(json)
}
