# opticalrs

Pure-Rust Blu-ray MPLS/CLPI, DVD IFO/VOB, and ISO9660/UDF optical disc I/O engine targeting `libbluray.so.2`.

- **FFmpeg Map Target:** `io-optical` (`libbluray.so.2, libdvdnav.so, libdvdread.so`)
- **Target SONAME:** `libbluray.so.2`
- **ABI Symbol Lock:** 76/76 `bd_*` symbols exported (clean diff against `docs/abi_symbols_lock.txt`)
- **Safety:** `#![forbid(unsafe_code)]` in `opticalrs-core`, `opticalrs`, and `opticalrs-diff-test`; zero external crates; `catch_unwind` and null/bounds guards in `opticalrs-capi`
- **DT_NEEDED:** `libgcc_s.so.1`, `libc.so.6`, `ld-linux-x86-64.so.2`

## Crates

- `crates/opticalrs-core`: Zero-dependency pure-Rust parsers and zero-copy iterators:
  - Blu-ray MPLS (`MPLS0100`/`0200`/`0300`): Header, AppInfoPlayList, PlayItems (45 kHz IN/OUT), SubPaths, STN PID/language table, PlayListMark chapters, ExtensionData bounds checks.
  - Blu-ray CLPI (`HDMV0100`/`0200`/`0300`): ClipInfo, SequenceInfo (ATC/STC), ProgramInfo (PMT PIDs & coding types), CPI EP_map (45 kHz PTS <-> SPN lookup).
  - Blu-ray M2TS (192-byte packets): Zero-copy iterator stripping 4-byte `TP_extra_header`, `0x47` sync validation, PID/PTS/DTS extraction.
  - DVD IFO (`DVDVIDEO-VMG` / `DVDVIDEO-VTS`) & VOB: Header, video/audio/subpicture attributes, PGC chapter/cell tables, 2048-byte MPEG-2 PS sector scanner.
  - ISO9660 / UDF: Primary Volume Descriptor (`CD001`), directory record parser, UDF `NSR02`/`NSR03` descriptor detection.
- `crates/opticalrs`: Safe facade re-exporting `opticalrs-core`.
- `crates/opticalrs-capi`: `cdylib` (`libbluray.so`, `SONAME libbluray.so.2`) exporting all 76 locked `bd_*` symbols with a 10,000-case fuzz hardening suite (`tests/hardening.rs`).
- `crates/opticalrs-diff-test`: Synthetic end-to-end Blu-ray, DVD, and ISO9660/UDF round-trip verification, real FFmpeg 6.1.1 MPEG-TS -> M2TS verification, and throughput benchmark.
- `crates/opticalrs-web`: Zero-dep `wasm32-unknown-unknown` Optical Disc Inspector (`web/opticalrs_web.wasm`, 107 KB) with obsidian `#070709` UI (`web/index.html`).

## Verification

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo build --release --workspace
cargo run --release -p opticalrs-diff-test
cargo build --release -p opticalrs-web --target wasm32-unknown-unknown
```

Benchmark & hardening summary (x86_64 Linux, release):
- `dlopen` parity vs `/lib/x86_64-linux-gnu/libbluray.so.2`: 76/76 `bd_*` symbols resolved, `ver=1.3.4`, `bd_open` on invalid path returns `NULL`, `bd_event_name` table matches system `libbluray.so.2` (`ANGLE`, `TITLE`, etc.), `bd_init`/`bd_close` OK.
- M2TS zero-copy iterator (`chunks_exact(192)` + `#[inline(always)]`):
  - Before: `6889.7 MB/s` (`37,627,071 pkts/s`)
  - After: `6924.9 MB/s` (`37,818,947 pkts/s`) synthetic (peaked at `8593.1 MB/s` across runs) and `8784.0 MB/s` on real FFmpeg 6.1.1 MPEG-TS -> M2TS (776 pkts, 0 invalid, PIDs `[0, 17, 256, 257, 4096]`, PTS `129600..295018`, 50 DTS packets).
- Fuzz hardening: bumped from 5,000 to **10,000** malformed MPLS/CLPI/IFO/VOB/ISO/M2TS cases, 0 panics.
