//! Directory-backed Blu-ray disc loader for `BDMV/` structures.

use std::fs;
use std::path::{Path, PathBuf};

use crate::clpi::{parse_clpi, ClpiInfo};
use crate::error::{OpticalError, Result};
use crate::mpls::{parse_mpls, MplsPlaylist};

/// Loaded playlist entry within a Blu-ray disc directory.
#[derive(Debug, Clone)]
pub struct BlurayTitleEntry {
    pub index: u32,
    pub playlist_id: u32,
    pub path: PathBuf,
    pub playlist: MplsPlaylist,
    pub total_bytes: u64,
}

/// Directory-backed Blu-ray disc handle.
#[derive(Debug, Clone)]
pub struct BlurayDisc {
    pub root: PathBuf,
    pub titles: Vec<BlurayTitleEntry>,
    pub has_bdmv: bool,
    pub has_aacs: bool,
    pub has_bdj: bool,
}

impl BlurayDisc {
    /// Open a Blu-ray directory containing `BDMV/PLAYLIST/*.mpls`.
    pub fn open_dir(root: impl AsRef<Path>) -> Result<Self> {
        let root_path = root.as_ref().to_path_buf();
        if !root_path.is_dir() {
            return Err(OpticalError::Io(format!(
                "disc path is not a directory: {}",
                root_path.display()
            )));
        }
        let bdmv_dir = root_path.join("BDMV");
        let has_bdmv = bdmv_dir.is_dir();
        if !has_bdmv {
            return Err(OpticalError::Io(format!(
                "missing BDMV directory under {}",
                root_path.display()
            )));
        }
        let has_aacs = root_path.join("AACS").is_dir();
        let has_bdj = bdmv_dir.join("BDJO").is_dir();

        let playlist_dir = bdmv_dir.join("PLAYLIST");
        let mut titles = Vec::new();
        if playlist_dir.is_dir() {
            let mut entries: Vec<PathBuf> = fs::read_dir(&playlist_dir)?
                .filter_map(|e| e.ok().map(|x| x.path()))
                .filter(|p| {
                    p.extension()
                        .and_then(|e| e.to_str())
                        .map(|e| e.eq_ignore_ascii_case("mpls"))
                        .unwrap_or(false)
                })
                .collect();
            entries.sort();

            for path in entries {
                let bytes = match fs::read(&path) {
                    Ok(b) => b,
                    Err(_) => continue,
                };
                let playlist = match parse_mpls(&bytes) {
                    Ok(pl) => pl,
                    Err(_) => continue,
                };
                let playlist_id = path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .and_then(|s| s.parse::<u32>().ok())
                    .unwrap_or(titles.len() as u32);
                let mut total_bytes = 0u64;
                for pi in &playlist.play_items {
                    let m2ts = bdmv_dir.join("STREAM").join(format!("{}.m2ts", pi.clip_id));
                    if let Ok(meta) = fs::metadata(&m2ts) {
                        total_bytes = total_bytes.saturating_add(meta.len());
                    }
                }
                titles.push(BlurayTitleEntry {
                    index: titles.len() as u32,
                    playlist_id,
                    path,
                    playlist,
                    total_bytes,
                });
            }
        }

        Ok(Self {
            root: root_path,
            titles,
            has_bdmv,
            has_aacs,
            has_bdj,
        })
    }

    /// Return the index of the main (longest duration) title, if any.
    pub fn main_title_index(&self) -> Option<u32> {
        self.titles
            .iter()
            .max_by_key(|t| t.playlist.total_duration_45khz())
            .map(|t| t.index)
    }

    /// Load and parse a CLPI file by clip ID (e.g. `"00001"`).
    pub fn read_clpi(&self, clip_id: &str) -> Result<ClpiInfo> {
        let path = self
            .root
            .join("BDMV")
            .join("CLIPINF")
            .join(format!("{clip_id}.clpi"));
        let bytes = fs::read(&path).map_err(OpticalError::from)?;
        parse_clpi(&bytes)
    }

    /// Resolve a relative path under the disc root.
    pub fn resolve_stream_path(&self, clip_id: &str) -> PathBuf {
        self.root
            .join("BDMV")
            .join("STREAM")
            .join(format!("{clip_id}.m2ts"))
    }
}
