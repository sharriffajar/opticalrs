#![forbid(unsafe_code)]
//! Synthetic corpus verification and zero-copy throughput benchmark for opticalrs.

use std::process::Command;
use std::time::Instant;

use opticalrs_core::{
    detect_udf_revision, parse_clpi, parse_dvd_ifo, parse_iso, parse_mpls, scan_m2ts, DvdIfoKind,
    M2tsIter, StreamCategory, UdfRevision, VobIter, DVD_SECTOR_SIZE, ISO_SECTOR_SIZE,
    M2TS_PACKET_SIZE,
};

fn build_synthetic_mpls() -> Vec<u8> {
    let mut out = vec![0u8; 40];
    out[0..4].copy_from_slice(b"MPLS");
    out[4..8].copy_from_slice(b"0200");

    // AppInfoPlayList (at offset 40, length 14 bytes body).
    let app_len: u32 = 14;
    out.extend_from_slice(&app_len.to_be_bytes());
    out.push(0); // reserved
    out.push(1); // playback_type = standard
    out.extend_from_slice(&0u16.to_be_bytes()); // playback_count
    out.extend_from_slice(&0u64.to_be_bytes()); // uo_mask
    out.extend_from_slice(&0x8000u16.to_be_bytes()); // random_access_flag

    // PlayList section.
    let playlist_start = out.len() as u32;
    out[8..12].copy_from_slice(&playlist_start.to_be_bytes());

    let mut stn_body = Vec::new();
    stn_body.extend_from_slice(&0u16.to_be_bytes()); // reserved
    stn_body.push(1); // num_video
    stn_body.push(1); // num_audio
    stn_body.push(1); // num_pg
    stn_body.push(0); // num_ig
    stn_body.push(0); // num_sec_audio
    stn_body.push(0); // num_sec_video
    stn_body.push(0); // num_pip_pg
    stn_body.extend_from_slice(&[0u8; 5]); // reserved

    // Video stream: H.264 (0x1B), PID 0x1011, 1080p (format 6, rate 1).
    stn_body.extend_from_slice(&[3, 1, 0x10, 0x11]);
    stn_body.extend_from_slice(&[2, 0x1B, 0x61]);
    // Audio stream: AC-3 (0x81), PID 0x1100, eng.
    stn_body.extend_from_slice(&[3, 1, 0x11, 0x00]);
    stn_body.extend_from_slice(&[5, 0x81, 0x61, b'e', b'n', b'g']);
    // PG subtitle stream: 0x90, PID 0x1200, eng.
    stn_body.extend_from_slice(&[3, 1, 0x12, 0x00]);
    stn_body.extend_from_slice(&[4, 0x90, b'e', b'n', b'g']);

    let mut item_body = Vec::new();
    item_body.extend_from_slice(b"00001"); // clip_id
    item_body.extend_from_slice(b"M2TS"); // codec_id
    item_body.extend_from_slice(&0x0001u16.to_be_bytes()); // cc=1
    item_body.push(0); // stc_id
    item_body.extend_from_slice(&0u32.to_be_bytes()); // in_time (0s)
    item_body.extend_from_slice(&(45_000u32 * 120).to_be_bytes()); // out_time (120s)
    item_body.extend_from_slice(&0u64.to_be_bytes()); // uo_mask
    item_body.push(0x80); // random_access_flag
    item_body.push(0); // still_mode
    item_body.extend_from_slice(&0u16.to_be_bytes()); // still_time
    item_body.extend_from_slice(&(stn_body.len() as u16).to_be_bytes());
    item_body.extend_from_slice(&stn_body);

    // SubPath (1 dummy SubPath with 1 SubPlayItem).
    let mut spi_body = Vec::new();
    spi_body.extend_from_slice(b"00002");
    spi_body.extend_from_slice(b"M2TS");
    spi_body.extend_from_slice(&0x0000_0002u32.to_be_bytes());
    spi_body.push(0); // stc_id
    spi_body.extend_from_slice(&0u32.to_be_bytes());
    spi_body.extend_from_slice(&(45_000u32 * 30).to_be_bytes());
    spi_body.extend_from_slice(&0u16.to_be_bytes()); // sync_play_item_id
    spi_body.extend_from_slice(&0u32.to_be_bytes()); // sync_start_pts

    let mut sp_body = Vec::new();
    sp_body.push(0);
    sp_body.push(4); // sub_path_type = Async Picture-in-Picture
    sp_body.extend_from_slice(&0u16.to_be_bytes());
    sp_body.push(0);
    sp_body.push(1); // num_sub_play_items
    sp_body.extend_from_slice(&(spi_body.len() as u16).to_be_bytes());
    sp_body.extend_from_slice(&spi_body);

    let mut pl_body = Vec::new();
    pl_body.extend_from_slice(&0u16.to_be_bytes()); // reserved
    pl_body.extend_from_slice(&1u16.to_be_bytes()); // num_play_items
    pl_body.extend_from_slice(&1u16.to_be_bytes()); // num_sub_paths
    pl_body.extend_from_slice(&(item_body.len() as u16).to_be_bytes());
    pl_body.extend_from_slice(&item_body);
    pl_body.extend_from_slice(&(sp_body.len() as u32).to_be_bytes());
    pl_body.extend_from_slice(&sp_body);

    out.extend_from_slice(&(pl_body.len() as u32).to_be_bytes());
    out.extend_from_slice(&pl_body);

    // PlayListMark (3 chapters at 0s, 40s, 80s).
    let mark_start = out.len() as u32;
    out[12..16].copy_from_slice(&mark_start.to_be_bytes());
    let mut mk_body = Vec::new();
    mk_body.extend_from_slice(&3u16.to_be_bytes());
    for ch in 0u32..3 {
        mk_body.push(0);
        mk_body.push(1); // entry mark (chapter)
        mk_body.extend_from_slice(&0u16.to_be_bytes());
        mk_body.extend_from_slice(&(ch * 40 * 45_000).to_be_bytes());
        mk_body.extend_from_slice(&0xFFFFu16.to_be_bytes());
        mk_body.extend_from_slice(&0u32.to_be_bytes());
    }
    out.extend_from_slice(&(mk_body.len() as u32).to_be_bytes());
    out.extend_from_slice(&mk_body);

    // ExtensionData (empty but present & bounds-checked).
    let ext_start = out.len() as u32;
    out[16..20].copy_from_slice(&ext_start.to_be_bytes());
    out.extend_from_slice(&4u32.to_be_bytes());
    out.extend_from_slice(&[0u8; 4]);

    out
}

fn build_synthetic_clpi() -> Vec<u8> {
    let mut out = vec![0u8; 40];
    out[0..4].copy_from_slice(b"HDMV");
    out[4..8].copy_from_slice(b"0200");

    // ClipInfo at offset 40.
    let mut clip = Vec::new();
    clip.extend_from_slice(&0u16.to_be_bytes());
    clip.push(1); // clip_stream_type
    clip.push(1); // application_type
    clip.extend_from_slice(&0u32.to_be_bytes()); // atc_flags
    clip.extend_from_slice(&30_000_000u32.to_be_bytes()); // ts_recording_rate
    clip.extend_from_slice(&100_000u32.to_be_bytes()); // num_source_packets
    out.extend_from_slice(&(clip.len() as u32).to_be_bytes());
    out.extend_from_slice(&clip);

    // SequenceInfo.
    let seq_start = out.len() as u32;
    out[8..12].copy_from_slice(&seq_start.to_be_bytes());
    let mut seq = Vec::new();
    seq.push(0);
    seq.push(1); // 1 ATC
    seq.extend_from_slice(&0u32.to_be_bytes()); // spn_atc_start
    seq.push(1); // 1 STC
    seq.push(0); // offset_stc_id
    seq.extend_from_slice(&0x1001u16.to_be_bytes()); // pcr_pid
    seq.extend_from_slice(&0u32.to_be_bytes()); // spn_stc_start
    seq.extend_from_slice(&0u32.to_be_bytes()); // presentation_start_time
    seq.extend_from_slice(&(45_000u32 * 120).to_be_bytes()); // presentation_end_time
    out.extend_from_slice(&(seq.len() as u32).to_be_bytes());
    out.extend_from_slice(&seq);

    // ProgramInfo.
    let prog_start = out.len() as u32;
    out[12..16].copy_from_slice(&prog_start.to_be_bytes());
    let mut prog = Vec::new();
    prog.push(0);
    prog.push(1); // num_prog
    prog.extend_from_slice(&0u32.to_be_bytes()); // spn_program_sequence_start
    prog.extend_from_slice(&0x0100u16.to_be_bytes()); // pmt_pid
    prog.push(2); // num_streams
    prog.push(1); // num_groups
                  // Video stream PID 0x1011
    prog.extend_from_slice(&0x1011u16.to_be_bytes());
    prog.push(2);
    prog.extend_from_slice(&[0x1B, 0x61]);
    // Audio stream PID 0x1100
    prog.extend_from_slice(&0x1100u16.to_be_bytes());
    prog.push(5);
    prog.extend_from_slice(&[0x81, 0x61, b'e', b'n', b'g']);
    out.extend_from_slice(&(prog.len() as u32).to_be_bytes());
    out.extend_from_slice(&prog);

    // CPI / EP_map.
    let cpi_start = out.len() as u32;
    out[16..20].copy_from_slice(&cpi_start.to_be_bytes());
    let mut cpi = vec![0, 1, 0, 1]; // cpi_type = 1, num_stream_pid = 1

    // Header for 1 stream (12 bytes):
    // pid=0x1011, ep_stream_type=1, num_ep_coarse=1, num_ep_fine=4, rel_addr=16
    cpi.extend_from_slice(&0x1011u16.to_be_bytes());
    // 10 bits res (0) + 4 bits type (1) + top 2 bits coarse (0) = 0x0004
    cpi.extend_from_slice(&0x0004u16.to_be_bytes());
    // num_coarse=1 (bits shifted left by 2 -> byte[2]=0, byte[3]=0x04) | top 2 bits fine=0
    cpi.push(0);
    cpi.push(0x04);
    // num_fine=4
    cpi.push(0);
    cpi.push(4);
    // ep_map_start_addr relative to cpi_body_start (4 + 12 = 16)
    cpi.extend_from_slice(&16u32.to_be_bytes());

    // EP_map block at rel_addr 16:
    // fine_rel = 4 (header) + 8 (1 coarse) = 12
    cpi.extend_from_slice(&12u32.to_be_bytes());
    // 1 coarse entry: ref_ep_fine_id=0, pts_ep_coarse=0, spn_ep_coarse=0
    cpi.extend_from_slice(&0u32.to_be_bytes());
    cpi.extend_from_slice(&0u32.to_be_bytes());
    // 4 fine entries: PTS 0, 10s, 20s, 30s (approx) -> SPN 0, 1000, 2500, 4000
    let fine_entries: &[(bool, u32, u32)] = &[
        (true, 0, 0),
        (false, 256, 1000),
        (false, 512, 2500),
        (false, 1024, 4000),
    ];
    for &(angle, pts_f, spn_f) in fine_entries {
        let w = (u32::from(angle) << 31) | ((pts_f & 0x7FF) << 17) | (spn_f & 0x1FFFF);
        cpi.extend_from_slice(&w.to_be_bytes());
    }
    out.extend_from_slice(&(cpi.len() as u32).to_be_bytes());
    out.extend_from_slice(&cpi);

    out
}

fn encode_pts(marker_prefix: u8, pts_90k: u64) -> [u8; 5] {
    let b0 = ((marker_prefix & 0x0F) << 4) | ((((pts_90k >> 30) & 0x07) as u8) << 1) | 0x01;
    let b1 = ((pts_90k >> 22) & 0xFF) as u8;
    let b2 = ((((pts_90k >> 15) & 0x7F) as u8) << 1) | 0x01;
    let b3 = ((pts_90k >> 7) & 0xFF) as u8;
    let b4 = (((pts_90k & 0x7F) as u8) << 1) | 0x01;
    [b0, b1, b2, b3, b4]
}

fn build_synthetic_m2ts(packet_count: usize) -> Vec<u8> {
    let mut out = vec![0u8; packet_count * M2TS_PACKET_SIZE];
    for i in 0..packet_count {
        let base = i * M2TS_PACKET_SIZE;
        let ats = (i as u32) * 1024;
        out[base..base + 4].copy_from_slice(&ats.to_be_bytes());
        out[base + 4] = 0x47;
        let pid: u16 = match i % 4 {
            0 | 1 => 0x1011,
            2 => 0x1100,
            _ => 0x1200,
        };
        let pusi = (i % 16) == 0;
        out[base + 5] = if pusi { 0x40 } else { 0x00 } | ((pid >> 8) as u8 & 0x1F);
        out[base + 6] = (pid & 0xFF) as u8;
        out[base + 7] = 0x10 | ((i as u8) & 0x0F); // payload only
        if pusi {
            let p = &mut out[base + 8..base + 8 + 14];
            p[0..4].copy_from_slice(&[0x00, 0x00, 0x01, 0xE0]);
            p[4..6].copy_from_slice(&[0x00, 0x00]);
            p[6] = 0x80;
            p[7] = 0x80; // PTS only
            p[8] = 5;
            let pts = encode_pts(0x02, (i as u64) * 3003);
            p[9..14].copy_from_slice(&pts);
        }
    }
    out
}

fn build_synthetic_dvd_ifo() -> Vec<u8> {
    let mut out = vec![0u8; DVD_SECTOR_SIZE * 2];
    out[0..12].copy_from_slice(b"DVDVIDEO-VTS");
    out[0x0C..0x10].copy_from_slice(&1u32.to_be_bytes());
    out[0x21] = 0x11; // v1.1
    out[0xCC..0xD0].copy_from_slice(&1u32.to_be_bytes()); // VTS_PGCI at sector 1

    // Video attr: MPEG-2, NTSC, 16:9, 720x480
    out[0x200] = 0x4C;
    out[0x201] = 0x00;
    // Audio attr: 1 AC-3 6ch eng stream
    out[0x202..0x204].copy_from_slice(&1u16.to_be_bytes());
    out[0x204..0x20C].copy_from_slice(&[0x04, 0x05, b'e', b'n', 0, 0, 0, 0]);
    // Subpic attr: 1 eng stream
    out[0x254..0x256].copy_from_slice(&1u16.to_be_bytes());
    out[0x256..0x25C].copy_from_slice(&[0x01, 0, b'e', b'n', 0, 0]);

    // VTS_PGCIT at sector 1.
    let pgcit = &mut out[DVD_SECTOR_SIZE..];
    pgcit[0..2].copy_from_slice(&1u16.to_be_bytes()); // 1 PGC
    pgcit[4..8].copy_from_slice(&(0x200u32).to_be_bytes()); // end address
    pgcit[12..16].copy_from_slice(&16u32.to_be_bytes()); // PGC #1 offset

    let pgc = &mut pgcit[16..];
    pgc[2] = 2; // 2 programs (chapters)
    pgc[3] = 2; // 2 cells
    pgc[4..8].copy_from_slice(&[0x01, 0x23, 0x45, 0xC0]); // 01:23:45 30fps
    pgc[0xE6..0xE8].copy_from_slice(&0xECu16.to_be_bytes()); // prog_map_off
    pgc[0xE8..0xEA].copy_from_slice(&0xF0u16.to_be_bytes()); // cell_pb_off
    pgc[0xEC] = 1;
    pgc[0xED] = 2;

    // Cell 1
    pgc[0xF0 + 4..0xF0 + 8].copy_from_slice(&[0x00, 0x40, 0x00, 0xC0]);
    pgc[0xF0 + 8..0xF0 + 12].copy_from_slice(&0u32.to_be_bytes());
    pgc[0xF0 + 20..0xF0 + 24].copy_from_slice(&1024u32.to_be_bytes());
    // Cell 2
    pgc[0x108 + 4..0x108 + 8].copy_from_slice(&[0x00, 0x43, 0x45, 0xC0]);
    pgc[0x108 + 8..0x108 + 12].copy_from_slice(&1025u32.to_be_bytes());
    pgc[0x108 + 20..0x108 + 24].copy_from_slice(&2048u32.to_be_bytes());

    out
}

fn build_synthetic_vob(sector_count: usize) -> Vec<u8> {
    let mut out = vec![0u8; sector_count * DVD_SECTOR_SIZE];
    for i in 0..sector_count {
        let base = i * DVD_SECTOR_SIZE;
        let s = &mut out[base..base + DVD_SECTOR_SIZE];
        s[0..4].copy_from_slice(&[0x00, 0x00, 0x01, 0xBA]);
        s[4] = 0x44; // MPEG-2 marker bits
        s[10..13].copy_from_slice(&[0x01, 0x89, 0xC3]);
        s[13] = 0xF8; // stuffing len = 0
        s[14..18].copy_from_slice(&[0x00, 0x00, 0x01, 0xE0]);
        s[20] = 0x80;
        s[21] = 0x80; // PTS only
        s[22] = 5;
        let pts = encode_pts(0x02, (i as u64) * 3003);
        s[23..28].copy_from_slice(&pts);
    }
    out
}

fn build_synthetic_iso_udf() -> Vec<u8> {
    let mut out = vec![0u8; 22 * ISO_SECTOR_SIZE];
    // Sector 16: ISO9660 PVD.
    let pvd = &mut out[16 * ISO_SECTOR_SIZE..17 * ISO_SECTOR_SIZE];
    pvd[0] = 1;
    pvd[1..6].copy_from_slice(b"CD001");
    pvd[6] = 1;
    pvd[8..40].copy_from_slice(format!("{:<32}", "OPTICALRS_SYS").as_bytes());
    pvd[40..72].copy_from_slice(format!("{:<32}", "SYNTH_BLURAY_VOL").as_bytes());
    // volume_space_size = 22
    pvd[80..84].copy_from_slice(&22u32.to_le_bytes());
    pvd[84..88].copy_from_slice(&22u32.to_be_bytes());
    // logical_block_size = 2048
    pvd[128..130].copy_from_slice(&2048u16.to_le_bytes());
    pvd[130..132].copy_from_slice(&2048u16.to_be_bytes());
    // Root directory record at offset 156 -> extent LBA 20, len 2048
    pvd[156] = 34;
    pvd[158..162].copy_from_slice(&20u32.to_le_bytes());
    pvd[162..166].copy_from_slice(&20u32.to_be_bytes());
    pvd[166..170].copy_from_slice(&2048u32.to_le_bytes());
    pvd[170..174].copy_from_slice(&2048u32.to_be_bytes());
    pvd[181] = 0x02; // directory
    pvd[188] = 1;
    pvd[189] = 0;

    // Sector 17: ISO terminator.
    let term = &mut out[17 * ISO_SECTOR_SIZE..18 * ISO_SECTOR_SIZE];
    term[0] = 255;
    term[1..6].copy_from_slice(b"CD001");
    term[6] = 1;

    // Sector 18: BEA01, Sector 19: NSR03, Sector 21: TEA01.
    out[18 * ISO_SECTOR_SIZE + 1..18 * ISO_SECTOR_SIZE + 6].copy_from_slice(b"BEA01");
    out[19 * ISO_SECTOR_SIZE + 1..19 * ISO_SECTOR_SIZE + 6].copy_from_slice(b"NSR03");
    out[21 * ISO_SECTOR_SIZE + 1..21 * ISO_SECTOR_SIZE + 6].copy_from_slice(b"TEA01");

    // Sector 20: Root directory entries (., .., BDMV, INDEX.BDM;1).
    let dir = &mut out[20 * ISO_SECTOR_SIZE..21 * ISO_SECTOR_SIZE];
    let mut pos = 0;
    let write_rec =
        |buf: &mut [u8], pos: &mut usize, name: &[u8], lba: u32, size: u32, is_dir: bool| {
            let len = (33 + name.len() + if name.len() % 2 == 0 { 1 } else { 0 }) as u8;
            buf[*pos] = len;
            buf[*pos + 2..*pos + 6].copy_from_slice(&lba.to_le_bytes());
            buf[*pos + 6..*pos + 10].copy_from_slice(&lba.to_be_bytes());
            buf[*pos + 10..*pos + 14].copy_from_slice(&size.to_le_bytes());
            buf[*pos + 14..*pos + 18].copy_from_slice(&size.to_be_bytes());
            buf[*pos + 25] = if is_dir { 0x02 } else { 0x00 };
            buf[*pos + 32] = name.len() as u8;
            buf[*pos + 33..*pos + 33 + name.len()].copy_from_slice(name);
            *pos += len as usize;
        };
    write_rec(dir, &mut pos, &[0], 20, 2048, true);
    write_rec(dir, &mut pos, &[1], 20, 2048, true);
    write_rec(dir, &mut pos, b"BDMV", 21, 2048, true);
    write_rec(dir, &mut pos, b"INDEX.BDM;1", 21, 512, false);

    out
}

fn main() {
    // 1. Blu-ray MPLS round-trip verification.
    let mpls_bytes = build_synthetic_mpls();
    let mpls = parse_mpls(&mpls_bytes).expect("MPLS parse failed");
    assert_eq!(mpls.version_str(), "0200");
    assert_eq!(mpls.play_items.len(), 1);
    assert_eq!(mpls.play_items[0].clip_id, "00001");
    assert_eq!(mpls.play_items[0].codec_id, "M2TS");
    assert_eq!(mpls.play_items[0].streams.len(), 3);
    assert_eq!(
        mpls.play_items[0].streams[0].category,
        StreamCategory::Video
    );
    assert_eq!(mpls.play_items[0].streams[0].pid, 0x1011);
    assert_eq!(mpls.play_items[0].streams[1].lang_str(), "eng");
    assert_eq!(mpls.sub_paths.len(), 1);
    assert_eq!(mpls.chapters().len(), 3);
    assert!(mpls.has_extension_data);
    println!(
        "[OK] MPLS0200: {} play_items, {} streams, {} sub_paths, {} chapters, {} ms",
        mpls.play_items.len(),
        mpls.play_items[0].streams.len(),
        mpls.sub_paths.len(),
        mpls.chapters().len(),
        mpls.total_duration_ms()
    );

    // 2. Blu-ray CLPI + EP_map verification.
    let clpi_bytes = build_synthetic_clpi();
    let clpi = parse_clpi(&clpi_bytes).expect("CLPI parse failed");
    assert_eq!(clpi.version_str(), "0200");
    assert_eq!(clpi.clip_info.num_source_packets, 100_000);
    assert_eq!(clpi.programs.len(), 1);
    assert_eq!(clpi.programs[0].streams.len(), 2);
    assert_eq!(clpi.ep_maps.len(), 1);
    assert_eq!(clpi.ep_maps[0].points.len(), 4);
    let seek_pt = clpi
        .seek_pts_to_spn(512 << 8)
        .expect("EP_map lookup failed");
    assert_eq!(seek_pt.spn, 2500);
    println!(
        "[OK] CLPI0200: {} packets, {} programs, {} EP_map points (seek -> SPN {})",
        clpi.clip_info.num_source_packets,
        clpi.programs.len(),
        clpi.ep_maps[0].points.len(),
        seek_pt.spn
    );

    // 3. M2TS zero-copy iterator & throughput benchmark.
    let m2ts_packets = 100_000usize;
    let m2ts_bytes = build_synthetic_m2ts(m2ts_packets);
    let stats = scan_m2ts(&m2ts_bytes);
    assert_eq!(stats.total_packets, m2ts_packets);
    assert_eq!(stats.invalid_packets, 0);
    assert_eq!(stats.unique_pids, vec![0x1011, 0x1100, 0x1200]);

    let iterations = 10usize;
    let start = Instant::now();
    let mut counted = 0usize;
    for _ in 0..iterations {
        for pkt in M2tsIter::new(&m2ts_bytes) {
            if pkt.pid == 0x1011 {
                counted += 1;
            }
        }
    }
    let elapsed = start.elapsed().as_secs_f64().max(1e-9);
    let total_bytes = (m2ts_bytes.len() * iterations) as f64;
    let mb_per_sec = (total_bytes / (1024.0 * 1024.0)) / elapsed;
    let pkts_per_sec = ((m2ts_packets * iterations) as f64) / elapsed;
    println!(
        "[OK] M2TS zero-copy: {m2ts_packets} pkts, pids={:?}, {mb_per_sec:.1} MB/s, {pkts_per_sec:.0} pkts/s (matched={counted})",
        stats.unique_pids
    );

    // 4. DVD IFO & VOB verification.
    let ifo_bytes = build_synthetic_dvd_ifo();
    let ifo = parse_dvd_ifo(&ifo_bytes).expect("DVD IFO parse failed");
    assert_eq!(ifo.kind, DvdIfoKind::Vts);
    assert_eq!(ifo.audio_attrs.len(), 1);
    assert_eq!(ifo.audio_attrs[0].lang_str(), "en");
    assert_eq!(ifo.subpic_attrs.len(), 1);
    assert_eq!(ifo.pgcs.len(), 1);
    assert_eq!(ifo.pgcs[0].cells.len(), 2);
    assert_eq!(ifo.pgcs[0].playback_time.hour, 1);

    let vob_bytes = build_synthetic_vob(1024);
    let vob_start = Instant::now();
    let vob_count = VobIter::new(&vob_bytes).count();
    let vob_elapsed = vob_start.elapsed().as_secs_f64().max(1e-9);
    let vob_mb_s = ((vob_bytes.len() as f64) / (1024.0 * 1024.0)) / vob_elapsed;
    assert_eq!(vob_count, 1024);
    println!(
        "[OK] DVD VTS IFO + VOB: {} PGCs, {} cells, {} sectors ({vob_mb_s:.1} MB/s)",
        ifo.pgcs.len(),
        ifo.pgcs[0].cells.len(),
        vob_count
    );

    // 5. ISO9660 + UDF NSR03 verification.
    let iso_bytes = build_synthetic_iso_udf();
    let iso = parse_iso(&iso_bytes).expect("ISO9660 parse failed");
    let pvd = iso.pvd.as_ref().expect("PVD missing");
    assert_eq!(pvd.volume_id, "SYNTH_BLURAY_VOL");
    assert_eq!(iso.udf_revision, UdfRevision::Nsr03);
    assert_eq!(detect_udf_revision(&iso_bytes), UdfRevision::Nsr03);
    assert_eq!(iso.root_entries.len(), 4);
    assert_eq!(iso.root_entries[3].name, "INDEX.BDM");
    println!(
        "[OK] ISO9660/UDF: vol='{}', udf={:?}, root_entries={}",
        pvd.volume_id,
        iso.udf_revision,
        iso.root_entries.len()
    );

    // 6. Real FFmpeg MPEG-TS -> M2TS corpus verification (if ffmpeg is installed).
    verify_real_ffmpeg_m2ts();

    println!("ALL SYNTHETIC AND REAL-CORPUS VERIFICATIONS PASSED");
}

fn verify_real_ffmpeg_m2ts() {
    let ts_path = "/tmp/opticalrs_ffmpeg_probe.ts";
    let status = Command::new("ffmpeg")
        .args([
            "-y",
            "-hide_banner",
            "-loglevel",
            "error",
            "-f",
            "lavfi",
            "-i",
            "testsrc=size=320x240:rate=25:duration=2",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:sample_rate=48000:duration=2",
            "-c:v",
            "mpeg2video",
            "-b:v",
            "800k",
            "-c:a",
            "mp2",
            "-b:a",
            "128k",
            "-f",
            "mpegts",
            ts_path,
        ])
        .status();
    let Ok(st) = status else {
        println!("[SKIP] Real FFmpeg M2TS check (ffmpeg not found)");
        return;
    };
    if !st.success() {
        println!("[SKIP] Real FFmpeg M2TS check (ffmpeg exited {st})");
        return;
    }
    let ts_bytes = std::fs::read(ts_path).expect("failed to read generated TS");
    let _ = std::fs::remove_file(ts_path);
    assert_eq!(ts_bytes.len() % 188, 0, "MPEG-TS not 188-byte aligned");

    // Wrap each 188-byte TS packet with a 4-byte TP_extra_header to produce 192-byte M2TS.
    let pkt_count = ts_bytes.len() / 188;
    let mut m2ts = Vec::with_capacity(pkt_count * M2TS_PACKET_SIZE);
    for (i, ts_pkt) in ts_bytes.chunks_exact(188).enumerate() {
        assert_eq!(ts_pkt[0], 0x47, "bad TS sync byte in FFmpeg output");
        let ats = (i as u32) * 192;
        m2ts.extend_from_slice(&ats.to_be_bytes());
        m2ts.extend_from_slice(ts_pkt);
    }

    let start = Instant::now();
    let stats = scan_m2ts(&m2ts);
    let elapsed = start.elapsed().as_secs_f64().max(1e-9);
    let mb_s = ((m2ts.len() as f64) / (1024.0 * 1024.0)) / elapsed;

    assert_eq!(stats.total_packets, pkt_count);
    assert_eq!(stats.invalid_packets, 0);
    assert!(
        stats.first_pts_90khz.is_some() && stats.last_pts_90khz.is_some(),
        "expected real PTS timestamps from FFmpeg MPEG-TS"
    );
    assert!(
        stats.last_pts_90khz.unwrap() > stats.first_pts_90khz.unwrap(),
        "expected PTS to advance across 2-second clip"
    );
    // Verify DTS extraction count as well.
    let dts_count = M2tsIter::new(&m2ts)
        .filter(|p| p.dts_90khz.is_some())
        .count();
    assert!(
        dts_count > 0,
        "expected real DTS timestamps from FFmpeg B/P-frame MPEG-2 TS"
    );
    println!(
        "[OK] Real FFmpeg M2TS: {} pkts, pids={:?}, first_pts={:?}, last_pts={:?}, dts_pkts={}, {mb_s:.1} MB/s",
        stats.total_packets,
        stats.unique_pids,
        stats.first_pts_90khz,
        stats.last_pts_90khz,
        dts_count
    );
}
