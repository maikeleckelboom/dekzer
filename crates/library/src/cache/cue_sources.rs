//! Verified lengths of a CUE sheet's audio files, keyed by the sheet's
//! revision, so an offline file keeps its place in the program timeline.
use super::{Cache, Stamp};
use rusqlite::params;
use std::path::Path;

/// An audio file as a revision of its CUE sheet last saw it.
pub struct CueSource {
    pub stamp: Stamp,
    pub rate: u32,
    pub frames: usize,
    pub stream_key: Option<u32>,
}

impl Cache {
    pub(crate) fn remember_cue_source(
        &self,
        sheet: &Path,
        sheet_stamp: &Stamp,
        path: &Path,
        source: &CueSource,
    ) -> rusqlite::Result<()> {
        self.0
            .prepare_cached(
                "INSERT OR REPLACE INTO cue_sources(sheet,sheet_bytes,sheet_modified,path,bytes,modified,rate,frames,stream)
                 VALUES(?,?,?,?,?,?,?,?,?)",
            )?
            .execute(params![
                sheet.as_os_str().as_encoded_bytes(),
                sheet_stamp.bytes,
                sheet_stamp.modified,
                path.as_os_str().as_encoded_bytes(),
                source.stamp.bytes,
                source.stamp.modified,
                source.rate,
                source.frames as i64,
                source.stream_key
            ])?;
        Ok(())
    }

    pub(crate) fn cue_source(
        &self,
        sheet: &Path,
        sheet_stamp: &Stamp,
        path: &Path,
    ) -> Option<CueSource> {
        self.0
            .prepare_cached(
                "SELECT bytes,modified,rate,frames,stream FROM cue_sources
                 WHERE sheet=? AND sheet_bytes=? AND sheet_modified=? AND path=?",
            )
            .ok()?
            .query_row(
                params![
                    sheet.as_os_str().as_encoded_bytes(),
                    sheet_stamp.bytes,
                    sheet_stamp.modified,
                    path.as_os_str().as_encoded_bytes()
                ],
                |r| {
                    Ok(CueSource {
                        stamp: Stamp {
                            bytes: r.get(0)?,
                            modified: r.get(1)?,
                        },
                        rate: r.get(2)?,
                        frames: r.get::<_, i64>(3)? as usize,
                        stream_key: r.get(4)?,
                    })
                },
            )
            .ok()
    }
}
