# opticalrs Roadmap

Target node: `io-optical` (`libbluray.so.2, libdvdnav.so, libdvdread.so`).

## Completed (v0.1.0)

- Zero-dependency pure-Rust `opticalrs-core` (`#![forbid(unsafe_code)]`)
  - Blu-ray MPLS (`0100`/`0200`/`0300`), CLPI (`0100`/`0200`/`0300`) with EP_map PTS <-> SPN lookup, and zero-copy 192-byte M2TS iterator
  - DVD VMG/VTS IFO parser with PGC/cell tables and 2048-byte MPEG-2 PS VOB sector scanner
  - ISO9660 (`CD001`) PVD + directory record reader and UDF `NSR02`/`NSR03` detection
- `opticalrs-capi` (`libbluray.so.2`): 76/76 locked `bd_*` symbols exported, clean `DT_NEEDED`, `catch_unwind` + null/bounds guards, `dlopen` parity verified against system `/lib/x86_64-linux-gnu/libbluray.so.2` (`bd_open` NULL on invalid path, `bd_event_name` table aligned)
- 10,000-case malformed disc/stream fuzz hardening suite (0 panics)
- `opticalrs-diff-test`: Synthetic Blu-ray, DVD, and ISO9660/UDF round-trip verification, real FFmpeg 6.1.1 MPEG-TS -> M2TS corpus verification (PIDs, PTS, DTS), and throughput benchmark
- `chunks_exact` zero-copy iterator optimizations across M2TS and DVD VOB scanners plus `#[inline]` EP_map binary search lookup
- `opticalrs-web` + `web/index.html`: Zero-dep WASM Optical Disc Inspector (107 KB)
- `.github/workflows/ci.yml`

## Planned

- Full UDF 2.50/2.60 partition map and file entry traversal for unmounted Blu-ray `.iso` images
- Real-world corpus regression tests against non-encrypted Blu-ray/DVD test samples
- Multi-PlayItem seamless playback stitching and CLPI EP_map-backed `bd_seek_time`
- Optional `libdvdread.so` / `libdvdnav.so` C ABI facades
