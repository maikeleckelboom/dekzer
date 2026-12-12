use anyhow::{Context, Result, ensure};
use media_core::VerifiedSource;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use waveform_core::{
    FrameRange, SampleRate, Segment, SourceInfo, SourceKey,
    analysis::ChannelPower,
    thumbnail::{Appearance, ThumbnailKey},
};

/// A CUE program describes an interval in 75-Hz ticks. The default is the whole stream.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct CueSpan {
    pub start: u64,
    pub end: Option<u64>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Stream {
    pub scheme: String,
    pub audio: [u8; 32],
    pub id: u32,
    pub rate: u32,
    pub frames: u64,
}

/// Verify and interpret a physical source once on a worker, then bind any number of chapters.
#[derive(Clone, Debug)]
pub struct BoundSource {
    pub(crate) path: PathBuf,
    pub(crate) container: [u8; 32],
    pub(crate) stream: Stream,
    default_stream: bool,
}

impl BoundSource {
    pub fn open(path: &Path, stream: Option<u32>) -> Result<Self> {
        Self::open_while(path, stream, &|| true)
    }

    pub fn open_while(path: &Path, stream: Option<u32>, alive: &dyn Fn() -> bool) -> Result<Self> {
        ensure!(
            path.is_absolute(),
            "An analysis source requires an absolute path"
        );
        let verified = VerifiedSource::open_while(path, alive)?;
        Self::from_verified(&verified, stream, alive)
    }
    pub fn from_verified(
        verified: &VerifiedSource,
        stream: Option<u32>,
        alive: &dyn Fn() -> bool,
    ) -> Result<Self> {
        let path = verified.path();
        let mut reader = media_core::MediaSource::from_file_while(verified.reader()?, alive)?
            .select_while(stream, alive)?;
        let frames = reader.require_length_while(alive)?;
        ensure!(
            frames > 0 && frames <= i64::MAX as u64,
            "Invalid source frame count"
        );
        let audio = verified.audio_revision();
        verified.revalidate_while(alive)?;
        Ok(Self {
            path: path.into(),
            container: *verified.revision().as_bytes(),
            default_stream: stream.is_none(),
            stream: Stream {
                scheme: audio.scheme().into(),
                audio: *audio.as_bytes(),
                id: reader.stream_id(),
                rate: reader.sample_rate(),
                frames,
            },
        })
    }

    pub(crate) fn from_manifest(source: &VerifiedSource, stream: Stream) -> Self {
        Self {
            path: source.path().into(),
            container: *source.revision().as_bytes(),
            stream,
            default_stream: true,
        }
    }

    pub fn sample_rate(&self) -> u32 {
        self.stream.rate
    }
    pub fn frame_count(&self) -> u64 {
        self.stream.frames
    }
    pub fn stream_id(&self) -> u32 {
        self.stream.id
    }

    pub fn target(&self, span: CueSpan) -> Result<Target> {
        let spec = self.stream.span(span)?;
        self.frames(spec.first, spec.end)
    }

    pub fn frames(&self, first: u64, end: u64) -> Result<Target> {
        ensure!(
            first < end && end <= self.stream.frames,
            "Interval exceeds the selected stream timeline"
        );
        Ok(Target {
            path: self.path.clone(),
            container: self.container,
            default_stream: self.default_stream,
            spec: Spec {
                stream: self.stream.clone(),
                first,
                end,
            },
        })
    }
}

/// A previously verified stream interval. A new bind rechecks a path, even if its stamp is identical.
#[derive(Clone, Debug)]
pub struct Target {
    pub(crate) path: PathBuf,
    pub(crate) container: [u8; 32],
    pub(crate) default_stream: bool,
    pub(crate) spec: Spec,
}
impl Target {
    pub fn sample_rate(&self) -> u32 {
        self.spec.stream.rate
    }
    pub fn bind(path: &Path, stream: Option<u32>, span: CueSpan) -> Result<Self> {
        BoundSource::open(path, stream)?.target(span)
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Check the exact catalog chapter, or an explicitly requested subrange
    /// relative to it, against a worker-verified target.
    pub fn matches_catalog(
        &self,
        container: Option<[u8; 32]>,
        scheme: Option<&str>,
        audio: Option<[u8; 32]>,
        span: CueSpan,
        region: Option<std::ops::Range<u64>>,
    ) -> bool {
        if !self.default_stream
            || (container != Some(self.container)
                && (scheme != Some(&self.spec.stream.scheme)
                    || audio != Some(self.spec.stream.audio)))
        {
            return false;
        }
        let Ok(chapter) = self.spec.stream.span(span) else {
            return false;
        };
        let expected = match region {
            Some(r) if r.start < r.end && r.end <= chapter.end - chapter.first => {
                chapter.first + r.start..chapter.first + r.end
            }
            Some(_) => return false,
            None => chapter.first..chapter.end,
        };
        expected == self.interval()
    }

    pub fn interval(&self) -> std::ops::Range<u64> {
        self.spec.first..self.spec.end
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Spec {
    pub stream: Stream,
    pub first: u64,
    pub end: u64,
}

impl Stream {
    pub(crate) fn span(&self, span: CueSpan) -> Result<Spec> {
        let frame = |tick| {
            media_core::frame_at_cue_tick(tick, self.rate)
                .context("CD timecode exceeds the stream timeline")
        };
        let first = frame(span.start)?;
        let end = span.end.map(frame).transpose()?.unwrap_or(self.frames);
        ensure!(
            first < end && end <= self.frames,
            "Interval exceeds the selected stream timeline"
        );
        Ok(Spec {
            stream: self.clone(),
            first,
            end,
        })
    }
}

impl Spec {
    pub fn source_key(&self) -> Result<[u8; 32]> {
        Ok(Sha256::digest(serde_json::to_vec(&self.stream)?).into())
    }

    pub fn thumbnail_key(&self) -> Result<ThumbnailKey> {
        let hash = self.source_key()?;
        // Waveform Native uses two 64-bit labels inside its payload. The surrounding
        // manifest always binds the complete 256-bit digest and stream interpretation.
        let word = |n| u64::from_le_bytes(hash[n..n + 8].try_into().unwrap());
        let source = SourceKey::new(word(0), word(8));
        let info = SourceInfo::new(SampleRate::new(self.stream.rate)?, self.stream.frames)?;
        let segment = Segment::new(source, info, FrameRange::new(self.first, self.end)?)?;
        Ok(ThumbnailKey::new(
            segment,
            Appearance::Spectral(ChannelPower::Stereo),
        )?)
    }
}

#[cfg(windows)]
pub(crate) fn path_bytes(path: &Path) -> Vec<u8> {
    use std::os::windows::ffi::OsStrExt;
    path.as_os_str()
        .encode_wide()
        .flat_map(u16::to_le_bytes)
        .collect()
}
#[cfg(windows)]
pub(crate) fn decode_path(bytes: Vec<u8>) -> Result<PathBuf> {
    use std::{ffi::OsString, os::windows::ffi::OsStringExt};
    let (pairs, rest) = bytes.as_chunks::<2>();
    ensure!(rest.is_empty(), "Invalid stored Windows path");
    let wide: Vec<_> = pairs.iter().copied().map(u16::from_le_bytes).collect();
    Ok(OsString::from_wide(&wide).into())
}
#[cfg(unix)]
pub(crate) fn path_bytes(path: &Path) -> Vec<u8> {
    use std::os::unix::ffi::OsStrExt;
    path.as_os_str().as_bytes().to_vec()
}
#[cfg(unix)]
pub(crate) fn decode_path(bytes: Vec<u8>) -> Result<PathBuf> {
    use std::{ffi::OsString, os::unix::ffi::OsStringExt};
    Ok(OsString::from_vec(bytes).into())
}
