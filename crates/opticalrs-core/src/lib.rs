#![forbid(unsafe_code)]
//! Pure-Rust Blu-ray MPLS/CLPI, DVD IFO/VOB, and ISO9660/UDF optical disc I/O engine.

pub mod be;
pub mod clpi;
pub mod disc;
pub mod dvd;
pub mod error;
pub mod iso;
pub mod m2ts;
pub mod mpls;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub const MAP_ID: &str = "io-optical";

pub use clpi::{
    parse_clpi, AtcSequence, ClipInfo, ClpiInfo, ClpiProgram, ClpiStream, EpMap, EpMapPoint,
    StcSequence,
};
pub use disc::{BlurayDisc, BlurayTitleEntry};
pub use dvd::{
    parse_dvd_ifo, DvdAudioAttr, DvdCellPlayback, DvdIfo, DvdIfoKind, DvdPgc, DvdSubpicAttr,
    DvdTime, DvdVideoAttr, VobIter, VobSector, DVD_SECTOR_SIZE,
};
pub use error::{OpticalError, Result};
pub use iso::{
    detect_udf_revision, parse_directory_records, parse_iso, parse_single_directory_record,
    IsoDirectoryRecord, IsoImageInfo, PrimaryVolumeDescriptor, UdfRevision, VolumeDescriptorInfo,
    ISO_SECTOR_SIZE,
};
pub use m2ts::{
    extract_pes_timestamps, scan_m2ts, M2tsIter, M2tsPacket, M2tsStats, M2TS_PACKET_SIZE,
    TS_PACKET_SIZE, TS_SYNC_BYTE,
};
pub use mpls::{
    parse_mpls, AppInfoPlayList, MplsAngle, MplsPlaylist, MplsStream, PlayItem, PlayListMark,
    StreamCategory, SubPath, SubPlayItem,
};
