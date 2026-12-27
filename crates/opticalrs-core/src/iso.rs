//! Minimal ISO9660 (`CD001`) and UDF (`NSR02`/`NSR03`) volume descriptor reader.

use crate::be::{read_both_u16, read_both_u32, trim_ascii_field};
use crate::error::{OpticalError, Result};

/// Standard ISO9660 / UDF logical sector size in bytes.
pub const ISO_SECTOR_SIZE: usize = 2048;
/// System area occupies sectors 0..16; Volume Descriptors start at sector 16.
pub const ISO_SYSTEM_AREA_SECTORS: usize = 16;

/// Detected UDF NSR descriptor revision in the Volume Recognition Sequence.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UdfRevision {
    /// No UDF NSR descriptor detected.
    None,
    /// `NSR02` (UDF 1.02 / 1.50).
    Nsr02,
    /// `NSR03` (UDF 2.00 / 2.01 / 2.50 / 2.60).
    Nsr03,
}

/// Parsed ISO9660 Volume Descriptor Set entry summary.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VolumeDescriptorInfo {
    pub sector: usize,
    pub descriptor_type: u8,
    pub identifier: [u8; 5],
    pub version: u8,
}

/// Parsed ISO9660 directory record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IsoDirectoryRecord {
    pub record_len: u8,
    pub ext_attr_len: u8,
    pub extent_lba: u32,
    pub data_len: u32,
    pub file_flags: u8,
    pub is_directory: bool,
    pub volume_seq_number: u16,
    pub name: String,
    pub raw_identifier: Vec<u8>,
}

/// Parsed ISO9660 Primary Volume Descriptor (`CD001`, type 1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrimaryVolumeDescriptor {
    pub system_id: String,
    pub volume_id: String,
    pub volume_space_size: u32,
    pub volume_set_size: u16,
    pub volume_sequence_number: u16,
    pub logical_block_size: u16,
    pub path_table_size: u32,
    pub root_directory: IsoDirectoryRecord,
    pub publisher_id: String,
    pub application_id: String,
}

/// High-level summary of an ISO9660 / UDF image.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IsoImageInfo {
    pub pvd: Option<PrimaryVolumeDescriptor>,
    pub udf_revision: UdfRevision,
    pub has_bea01: bool,
    pub has_tea01: bool,
    pub descriptors: Vec<VolumeDescriptorInfo>,
    pub root_entries: Vec<IsoDirectoryRecord>,
}

/// Parse an ISO9660/UDF image from a byte slice.
pub fn parse_iso(data: &[u8]) -> Result<IsoImageInfo> {
    let start_offset = ISO_SYSTEM_AREA_SECTORS * ISO_SECTOR_SIZE;
    if data.len() < start_offset + ISO_SECTOR_SIZE {
        return Err(OpticalError::UnexpectedEof {
            context: "iso9660",
            offset: start_offset,
            needed: ISO_SECTOR_SIZE,
            available: data.len().saturating_sub(start_offset),
        });
    }

    let mut descriptors = Vec::new();
    let mut pvd: Option<PrimaryVolumeDescriptor> = None;
    let mut udf_revision = UdfRevision::None;
    let mut has_bea01 = false;
    let mut has_tea01 = false;

    let max_sectors = data.len() / ISO_SECTOR_SIZE;
    // Cap descriptor scan to prevent runaway loops on adversarial images.
    let scan_limit = max_sectors.min(ISO_SYSTEM_AREA_SECTORS + 64);

    for sector in ISO_SYSTEM_AREA_SECTORS..scan_limit {
        let base = sector * ISO_SECTOR_SIZE;
        let desc = &data[base..base + ISO_SECTOR_SIZE];
        let desc_type = desc[0];
        let ident: [u8; 5] = [desc[1], desc[2], desc[3], desc[4], desc[5]];
        let version = desc[6];

        match &ident {
            b"CD001" => {
                descriptors.push(VolumeDescriptorInfo {
                    sector,
                    descriptor_type: desc_type,
                    identifier: ident,
                    version,
                });
                if desc_type == 1 && pvd.is_none() {
                    pvd = Some(parse_pvd(desc)?);
                } else if desc_type == 255 {
                    // Volume Descriptor Set Terminator. Keep scanning slightly for UDF VRS.
                }
            }
            b"BEA01" => {
                has_bea01 = true;
                descriptors.push(VolumeDescriptorInfo {
                    sector,
                    descriptor_type: desc_type,
                    identifier: ident,
                    version,
                });
            }
            b"NSR02" => {
                udf_revision = UdfRevision::Nsr02;
                descriptors.push(VolumeDescriptorInfo {
                    sector,
                    descriptor_type: desc_type,
                    identifier: ident,
                    version,
                });
            }
            b"NSR03" => {
                udf_revision = UdfRevision::Nsr03;
                descriptors.push(VolumeDescriptorInfo {
                    sector,
                    descriptor_type: desc_type,
                    identifier: ident,
                    version,
                });
            }
            b"TEA01" => {
                has_tea01 = true;
                descriptors.push(VolumeDescriptorInfo {
                    sector,
                    descriptor_type: desc_type,
                    identifier: ident,
                    version,
                });
                break;
            }
            b"BOOT2" => {
                descriptors.push(VolumeDescriptorInfo {
                    sector,
                    descriptor_type: desc_type,
                    identifier: ident,
                    version,
                });
            }
            _ => {
                if desc.iter().all(|&b| b == 0) && !descriptors.is_empty() {
                    break;
                }
            }
        }
    }

    if pvd.is_none() && udf_revision == UdfRevision::None && !has_bea01 {
        let first = &data[start_offset..start_offset + 6];
        return Err(OpticalError::InvalidMagic {
            context: "iso9660",
            expected: "CD001 or BEA01/NSR02/NSR03",
            found: [first[1], first[2], first[3], first[4]],
        });
    }

    let root_entries = if let Some(ref primary) = pvd {
        let block_size = if primary.logical_block_size > 0 {
            primary.logical_block_size as usize
        } else {
            ISO_SECTOR_SIZE
        };
        let root_off = (primary.root_directory.extent_lba as usize).checked_mul(block_size);
        let root_len = primary.root_directory.data_len as usize;
        if let Some(off) = root_off {
            if let Some(end) = off.checked_add(root_len) {
                if end <= data.len() {
                    parse_directory_records(&data[off..end])
                } else {
                    Vec::new()
                }
            } else {
                Vec::new()
            }
        } else {
            Vec::new()
        }
    } else {
        Vec::new()
    };

    Ok(IsoImageInfo {
        pvd,
        udf_revision,
        has_bea01,
        has_tea01,
        descriptors,
        root_entries,
    })
}

/// Detect UDF `NSR02`/`NSR03` descriptor presence anywhere in the Volume Recognition Sequence.
pub fn detect_udf_revision(data: &[u8]) -> UdfRevision {
    let start_offset = ISO_SYSTEM_AREA_SECTORS * ISO_SECTOR_SIZE;
    if data.len() < start_offset + ISO_SECTOR_SIZE {
        return UdfRevision::None;
    }
    let max_sectors = (data.len() / ISO_SECTOR_SIZE).min(ISO_SYSTEM_AREA_SECTORS + 64);
    for sector in ISO_SYSTEM_AREA_SECTORS..max_sectors {
        let base = sector * ISO_SECTOR_SIZE;
        let ident = &data[base + 1..base + 6];
        if ident == b"NSR03" {
            return UdfRevision::Nsr03;
        }
        if ident == b"NSR02" {
            return UdfRevision::Nsr02;
        }
        if ident == b"TEA01" {
            break;
        }
    }
    UdfRevision::None
}

fn parse_pvd(desc: &[u8]) -> Result<PrimaryVolumeDescriptor> {
    if desc.len() < ISO_SECTOR_SIZE {
        return Err(OpticalError::UnexpectedEof {
            context: "iso9660.pvd",
            offset: 0,
            needed: ISO_SECTOR_SIZE,
            available: desc.len(),
        });
    }
    let system_id = trim_ascii_field(&desc[8..40]);
    let volume_id = trim_ascii_field(&desc[40..72]);
    let volume_space_size = read_both_u32(desc, 80).unwrap_or(0);
    let volume_set_size = read_both_u16(desc, 120).unwrap_or(0);
    let volume_sequence_number = read_both_u16(desc, 124).unwrap_or(0);
    let logical_block_size = read_both_u16(desc, 128).unwrap_or(ISO_SECTOR_SIZE as u16);
    let path_table_size = read_both_u32(desc, 132).unwrap_or(0);
    let root_directory =
        parse_single_directory_record(&desc[156..190]).ok_or(OpticalError::InvalidData {
            context: "iso9660.pvd",
            detail: "invalid root directory record",
        })?;
    let publisher_id = trim_ascii_field(&desc[318..446]);
    let application_id = trim_ascii_field(&desc[574..702]);

    Ok(PrimaryVolumeDescriptor {
        system_id,
        volume_id,
        volume_space_size,
        volume_set_size,
        volume_sequence_number,
        logical_block_size,
        path_table_size,
        root_directory,
        publisher_id,
        application_id,
    })
}

/// Parse all directory records contained in a directory extent slice.
pub fn parse_directory_records(extent: &[u8]) -> Vec<IsoDirectoryRecord> {
    let mut records = Vec::new();
    let mut pos = 0usize;
    while pos < extent.len() {
        let len = extent[pos] as usize;
        if len == 0 {
            // Skip zero padding to the next 2048-byte sector boundary.
            let next_sector = ((pos / ISO_SECTOR_SIZE) + 1) * ISO_SECTOR_SIZE;
            if next_sector <= pos || next_sector >= extent.len() {
                break;
            }
            pos = next_sector;
            continue;
        }
        let end = match pos.checked_add(len) {
            Some(e) if e <= extent.len() => e,
            _ => break,
        };
        if let Some(rec) = parse_single_directory_record(&extent[pos..end]) {
            records.push(rec);
        }
        pos = end;
    }
    records
}

/// Parse a single ISO9660 directory record from a slice.
pub fn parse_single_directory_record(buf: &[u8]) -> Option<IsoDirectoryRecord> {
    if buf.len() < 34 {
        return None;
    }
    let record_len = buf[0];
    if record_len < 34 || (record_len as usize) > buf.len() {
        return None;
    }
    let ext_attr_len = buf[1];
    let extent_lba = read_both_u32(buf, 2)?;
    let data_len = read_both_u32(buf, 10)?;
    let file_flags = buf[25];
    let is_directory = (file_flags & 0x02) != 0;
    let volume_seq_number = read_both_u16(buf, 28)?;
    let id_len = buf[32] as usize;
    let id_end = 33usize.checked_add(id_len)?;
    if id_end > record_len as usize {
        return None;
    }
    let raw_id = &buf[33..id_end];
    let name = decode_iso_identifier(raw_id);
    Some(IsoDirectoryRecord {
        record_len,
        ext_attr_len,
        extent_lba,
        data_len,
        file_flags,
        is_directory,
        volume_seq_number,
        name,
        raw_identifier: raw_id.to_vec(),
    })
}

fn decode_iso_identifier(raw: &[u8]) -> String {
    if raw == [0] {
        return ".".to_string();
    }
    if raw == [1] {
        return "..".to_string();
    }
    let mut s = String::with_capacity(raw.len());
    for &b in raw {
        if b.is_ascii_graphic() || b == b' ' {
            s.push(b as char);
        } else {
            s.push('?');
        }
    }
    if let Some(stripped) = s.strip_suffix(";1") {
        stripped.to_string()
    } else {
        s
    }
}
