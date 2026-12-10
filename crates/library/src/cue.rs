mod source;
pub(crate) use source::{SheetProgram, SheetReader};

pub(crate) const MAX_SHEET_BYTES: u64 = 1 << 20;

use crate::library::{CueSlice, Track};
use anyhow::{Context, Result, bail, ensure};
use std::{
    io::Read,
    path::{Path, PathBuf},
};

fn time(s: &str) -> Result<u64> {
    let mut fields = s.split(':');
    let mut part = || -> Result<u64> { Ok(fields.next().context("Incomplete CUE time")?.parse()?) };
    let (m, s, f) = (part()?, part()?, part()?);
    ensure!(
        fields.next().is_none() && m <= 10080 && s < 60 && f < 75,
        "Invalid CUE time"
    );
    Ok((m * 60 + s) * 75 + f)
}
fn value(s: &str) -> Result<(&str, &str)> {
    let s = s.trim();
    if let Some(rest) = s.strip_prefix('"') {
        rest.split_once('"').context("Unclosed CUE string")
    } else {
        Ok(s.split_once(char::is_whitespace).unwrap_or((s, "")))
    }
}
fn title(s: &str) -> Result<String> {
    Ok(if s.trim().starts_with('"') {
        value(s)?.0
    } else {
        s.trim()
    }
    .to_owned())
}
pub fn read(sheet: &Path) -> Result<Vec<Track>> {
    Ok(SheetReader::new(sheet.parent().unwrap_or(Path::new("")))
        .read(sheet, &|| true)?
        .tracks)
}
struct Declared {
    tracks: Vec<Track>,
    // True only for exactly one FILE naming a bare sibling.
    local_image: bool,
}
fn read_text(input: impl Read) -> Result<String> {
    let mut bytes = Vec::new();
    input.take(MAX_SHEET_BYTES + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64 <= MAX_SHEET_BYTES, "Sheet exceeds 1 MiB");
    Ok(String::from_utf8(bytes).unwrap_or_else(|e| {
        encoding_rs::WINDOWS_1252
            .decode_without_bom_handling(e.as_bytes())
            .0
            .into_owned()
    }))
}
fn commands(text: &str) -> impl Iterator<Item = (&str, &str)> {
    text.trim_start_matches('\u{feff}').lines().map(|line| {
        let line = line.trim();
        let (key, args) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
        (key, args.trim())
    })
}
fn read_declared(sheet: &Path, input: impl Read) -> Result<Declared> {
    parse(sheet, &read_text(input)?)
}

/// A failed program supplies no intervals. Its individually readable FILE
/// declarations can still reserve recordings outside the sheet's own folder.
pub(crate) fn file_references(sheet: &Path, input: impl Read) -> Result<Vec<Option<PathBuf>>> {
    let text = read_text(input)?;
    let dir = sheet.parent().unwrap_or(Path::new(""));
    Ok(commands(&text)
        .filter(|(key, _)| key.eq_ignore_ascii_case("FILE"))
        .map(|(_, args)| {
            let (name, _) = value(args).ok()?;
            (!name.is_empty()).then(|| dir.join(name))
        })
        .collect())
}
fn parse(sheet: &Path, text: &str) -> Result<Declared> {
    let mut local_image = false;
    let mut source: Option<PathBuf> = None;
    let (mut album, mut artist) = (String::new(), String::new());
    let mut tracks: Vec<Track> = Vec::new();
    let folder_disc = crate::library::folder_disc_number(sheet);
    let mut year = None;
    let mut in_track = false;
    for (key, args) in commands(text) {
        match key.to_ascii_uppercase().as_str() {
            "REM" if !in_track => {
                if let Some((k, v)) = args.split_once(char::is_whitespace)
                    && k.eq_ignore_ascii_case("DATE")
                {
                    year = v.trim().trim_matches('"').parse().ok();
                }
            }
            "FILE" => {
                let (file, _) = value(args)?;
                local_image = source.is_none()
                    && Path::new(file).file_name().is_some_and(|s| s == file)
                    && !file.contains(['/', '\\', ':']);
                let p = sheet.parent().unwrap_or(Path::new("")).join(file);
                // FILE explicitly identifies the asset. Probe when resolving the track.
                source = Some(p);
                in_track = false;
            }
            "TRACK" => {
                let (n, kind) = value(args)?;
                ensure!(
                    kind.trim().eq_ignore_ascii_case("audio"),
                    "Mixed-mode CUE is unsupported"
                );
                let n: u8 = n.parse()?;
                ensure!(
                    (1..=99).contains(&n)
                        && tracks
                            .last()
                            .and_then(|t| t.cue.as_ref())
                            .is_none_or(|d| d.number < n),
                    "Invalid track order"
                );
                let mut t = Track::file(source.clone().context("TRACK before FILE")?);
                t.title = format!("Track {n:02}");
                t.year = year;
                t.disc_number = folder_disc;
                t.album = album.clone();
                t.artist = artist.clone();
                t.album_artist = (!artist.is_empty()).then(|| artist.clone());
                t.cue = Some(CueSlice {
                    sheet: sheet.into(),
                    number: n,
                    start_tick: u64::MAX,
                    end_tick: None,
                });
                tracks.push(t);
                in_track = true;
            }
            "TITLE" if in_track => tracks.last_mut().unwrap().title = title(args)?,
            "PERFORMER" if in_track => {
                tracks.last_mut().unwrap().artist = title(args)?.trim().to_owned()
            }
            "TITLE" => album = title(args)?,
            "PERFORMER" => artist = title(args)?.trim().to_owned(),
            "INDEX" => {
                let (ix, val) = value(args)?;
                let stamp = time(val.trim())?;
                ensure!(in_track, "INDEX outside TRACK");
                if ix == "01" {
                    let d = tracks.last_mut().unwrap().cue.as_mut().unwrap();
                    ensure!(d.start_tick == u64::MAX, "Duplicate INDEX 01");
                    d.start_tick = stamp;
                }
            }
            "PREGAP" | "POSTGAP" if time(args)? != 0 => {
                bail!("Synthesized CUE gaps are unsupported")
            }
            _ => {}
        }
    }
    ensure!(!tracks.is_empty(), "Sheet contains no audio tracks");
    for i in (0..tracks.len()).rev() {
        let end = tracks
            .get(i + 1)
            .filter(|next| next.source == tracks[i].source)
            .and_then(|next| next.cue.as_ref().map(|d| d.start_tick));
        let d = tracks[i].cue.as_mut().unwrap();
        ensure!(
            d.start_tick != u64::MAX && end.is_none_or(|end| end > d.start_tick),
            "Missing or unordered INDEX 01"
        );
        d.end_tick = end;
        tracks[i].duration = end.map(|end| (end - d.start_tick) as f64 / 75.);
    }
    // Keep recorded audio before the first INDEX 01 reachable as a separate item.
    let mut result = Vec::new();
    let mut previous = None;
    for t in tracks {
        let d = t.cue.as_ref().unwrap();
        if previous.as_ref() != Some(&t.source) && d.start_tick > 0 {
            let mut pre = t.clone();
            pre.title = "Pre-track audio".into();
            pre.artist.clear();
            pre.cue = Some(CueSlice {
                number: 0,
                start_tick: 0,
                end_tick: Some(d.start_tick),
                sheet: sheet.into(),
            });
            pre.duration = Some(d.start_tick as f64 / 75.);
            result.push(pre);
        }
        previous = Some(t.source.clone());
        result.push(t);
    }
    Ok(Declared {
        tracks: result,
        local_image,
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn file_boundaries_and_recorded_pregaps() {
        let text = "TITLE Set\nFILE a.flac WAVE\nTRACK 01 AUDIO\nINDEX 01 00:01:00\nTRACK 02 AUDIO\nINDEX 00 00:02:00\nINDEX 01 00:02:01\nFILE b.wav WAVE\nTRACK 03 AUDIO\nINDEX 01 00:00:00";
        let p = parse(Path::new("album.cue"), text).unwrap().tracks;
        assert_eq!(p.len(), 4);
        assert_eq!(p[0].cue.as_ref().unwrap().end_tick, Some(75));
        assert_eq!(p[1].cue.as_ref().unwrap().end_tick, Some(151));
        assert_eq!(p[2].cue.as_ref().unwrap().end_tick, None);
        assert_eq!(p[3].source, Path::new("b.wav"));
    }
    #[test]
    fn incomplete_sheet_does_not_mask_source() {
        assert!(parse(Path::new("a.cue"), "FILE a.wav WAVE\nTRACK 01 AUDIO").is_err());
    }
}
