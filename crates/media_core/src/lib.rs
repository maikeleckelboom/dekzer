//! File-backed audio for workers, analysis tools and playback adapters.
//! Probe once, inspect the audio streams, then transfer ownership to one reader.
//! All offsets on an AudioReader are frames on the selected presentation timeline.
mod flac;
mod linear;
mod metadata;
mod wavpack;
mod webm;
pub use metadata::{MediaTags, read_tags};
mod movie;
mod reader;
pub use reader::{ChannelLayout, FrameLength, PcmBlock};
use std::{fs::File, io, path::Path, sync::OnceLock};
use symphonia::core::{
    codecs::registry::CodecRegistry,
    errors::Error,
    formats::{FormatReader, TrackType, probe::Hint},
    io::MediaSourceStream,
};

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}
fn unsupported(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::Unsupported, message.into())
}
// Reuse read-ahead when visiting adjacent headers or audio packets.
fn seek_file(stream: &mut MediaSourceStream<'_>, pos: u64) -> io::Result<()> {
    use std::io::{Seek, SeekFrom};
    use symphonia::core::io::SeekBuffered;
    if stream.stream_position()?.abs_diff(pos) < isize::MAX as u64
        && stream.seek_buffered(pos) == pos
    {
        return Ok(());
    }
    stream.seek(SeekFrom::Start(pos))?;
    Ok(())
}

fn provider_error(error: Error) -> io::Error {
    match error {
        Error::IoError(e) => e,
        Error::Unsupported(s) => unsupported(s),
        e => invalid(e.to_string()),
    }
}
fn codecs() -> &'static CodecRegistry {
    static REGISTRY: OnceLock<CodecRegistry> = OnceLock::new();
    REGISTRY.get_or_init(|| {
        let mut registry = CodecRegistry::new();
        symphonia::default::register_enabled_codecs(&mut registry);
        registry.register_audio_decoder::<symphonia_adapter_libopus::OpusDecoder>();
        registry
    })
}

/// Cheap candidates for automatic music indexing. General-purpose video containers
/// are accepted through explicit content probing.
pub fn is_music_path(path: &Path) -> bool {
    const AUDIO: &[&str] = &[
        "flac", "oga", "ogg", "opus", "wav", "wave", "bwf", "aif", "aiff", "aifc", "mp1", "mp2",
        "mp3", "aac", "adts", "m4a", "m4b", "caf", "mka", "weba", "au", "snd", "w64", "rf64",
        "bw64", "wv",
    ];
    path.extension()
        .and_then(|s| s.to_str())
        .is_some_and(|s| AUDIO.iter().any(|ext| s.eq_ignore_ascii_case(ext)))
}

#[derive(Debug, Clone)]
pub struct AudioStream {
    pub id: u32,
    pub codec: Option<&'static str>,
    /// Registered decoder for this encoding. Selection also validates container timing.
    pub decoder: Option<&'static str>,
    pub profile: Option<&'static str>,
    pub sample_rate: Option<u32>,
    pub bits_per_sample: Option<u32>,
    pub channel_layout: Option<String>,
    pub language: Option<String>,
    /// Container-level duration estimate for catalog display, in seconds.
    pub estimated_seconds: Option<f64>,
}

/// Owns an open file and its live demuxer. File replacement cannot redirect
/// subsequent track selection or MP4 edit inspection to a different file.
struct SymphoniaSource {
    reader: Box<dyn FormatReader>,
    file: File,
}
impl SymphoniaSource {
    fn probe(file: File, stream: MediaSourceStream<'static>, marker: [u8; 4]) -> io::Result<Self> {
        let reader: Box<dyn FormatReader> =
            if matches!(&marker, b".snd" | b"RF64" | b"BW64" | b"riff") {
                Box::new(linear::LinearReader::open(stream, marker)?)
            } else {
                symphonia::default::get_probe()
                    .probe(
                        &Hint::default(),
                        stream,
                        Default::default(),
                        Default::default(),
                    )
                    .map_err(provider_error)?
            };
        use symphonia::core::{
            codecs::audio::well_known::{CODEC_ID_ADPCM_IMA_WAV, CODEC_ID_ADPCM_MS},
            formats::well_known::FORMAT_ID_WAVE,
        };
        let adpcm = reader.format_info().format == FORMAT_ID_WAVE
            && reader
                .tracks()
                .first()
                .and_then(|t| t.codec_params.as_ref()?.audio())
                .is_some_and(|p| matches!(p.codec, CODEC_ID_ADPCM_MS | CODEC_ID_ADPCM_IMA_WAV));
        let reader = if adpcm {
            Box::new(linear::LinearReader::adpcm(reader)?) as Box<dyn FormatReader>
        } else {
            reader
        };
        Ok(Self { reader, file })
    }
    pub fn container(&self) -> &'static str {
        self.reader.format_info().short_name
    }
    pub fn default_stream_id(&self) -> Option<u32> {
        self.reader.default_track(TrackType::Audio).map(|t| t.id)
    }
    pub fn streams(&self) -> impl Iterator<Item = AudioStream> + '_ {
        self.reader.tracks().iter().filter_map(|t| {
            let p = t.codec_params.as_ref()?.audio()?;
            let info = codecs().get_audio_decoder(p.codec).map(|d| &d.codec.info);
            Some(AudioStream {
                id: t.id,
                codec: info.map(|i| i.short_name),
                decoder: info.map(|i| {
                    if i.short_name == "opus" {
                        "libopus"
                    } else {
                        "symphonia"
                    }
                }),
                profile: info
                    .and_then(|i| i.profiles.iter().find(|x| Some(x.profile) == p.profile))
                    .map(|x| x.short_name),
                sample_rate: p.sample_rate,
                bits_per_sample: p.bits_per_sample,
                channel_layout: p.channels.as_ref().map(ToString::to_string),
                estimated_seconds: t
                    .duration
                    .zip(t.time_base)
                    .map(|(d, tb)| {
                        d.get() as f64 * f64::from(tb.numer.get()) / f64::from(tb.denom.get())
                    })
                    .or_else(|| {
                        let info = self.reader.media_info();
                        info.duration.zip(info.time_base).map(|(d, tb)| {
                            d.get() as f64 * f64::from(tb.numer.get()) / f64::from(tb.denom.get())
                        })
                    }),
                language: t.language.clone(),
            })
        })
    }
}
enum Source {
    Standard(SymphoniaSource),
    WavPack(wavpack::WavPackReader),
}

/// Revision evidence taken from the opened object. Products can combine this
/// with a native file ID or a content digest for persistent cache identity.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SourceRevision {
    pub bytes: u64,
    pub modified: Option<std::time::SystemTime>,
}

pub struct MediaSource {
    inner: Source,
    revision: SourceRevision,
}
impl MediaSource {
    pub fn open(path: &Path) -> io::Result<Self> {
        Self::from_file(File::open(path)?)
    }
    pub fn from_file(mut file: File) -> io::Result<Self> {
        use std::io::{Read, Seek, SeekFrom};
        let metadata = file.metadata()?;
        let revision = SourceRevision {
            bytes: metadata.len(),
            modified: metadata.modified().ok(),
        };
        file.seek(SeekFrom::Start(0))?;
        let mut stream = MediaSourceStream::new(Box::new(file.try_clone()?), Default::default());
        let mut marker = [0; 4];
        stream.read_exact(&mut marker)?;
        stream.seek(SeekFrom::Start(0))?;
        let inner = if &marker == b"wvpk" {
            Source::WavPack(wavpack::WavPackReader::open(stream)?)
        } else {
            Source::Standard(SymphoniaSource::probe(file, stream, marker)?)
        };
        Ok(Self { inner, revision })
    }
    pub fn revision(&self) -> SourceRevision {
        self.revision
    }
    pub fn container(&self) -> &'static str {
        match &self.inner {
            Source::Standard(s) => s.container(),
            Source::WavPack(_) => "wavpack",
        }
    }
    pub fn provider(&self) -> &'static str {
        match &self.inner {
            Source::Standard(_) => "symphonia",
            Source::WavPack(_) => "oxideav-wavpack",
        }
    }
    pub fn default_stream_id(&self) -> Option<u32> {
        match &self.inner {
            Source::Standard(s) => s.default_stream_id(),
            Source::WavPack(_) => Some(0),
        }
    }
    pub fn streams(&self) -> impl Iterator<Item = AudioStream> + '_ {
        let (standard, wavpack) = match &self.inner {
            Source::Standard(s) => (Some(s), None),
            Source::WavPack(s) => (None, Some(s.properties())),
        };
        standard
            .into_iter()
            .flat_map(SymphoniaSource::streams)
            .chain(wavpack)
    }
    pub fn select(self, id: Option<u32>) -> io::Result<AudioReader> {
        self.select_while(id, &|| true)
    }
    /// May index packet headers. The predicate is checked during long indexing work.
    pub fn select_while(
        self,
        id: Option<u32>,
        alive: &dyn Fn() -> bool,
    ) -> io::Result<AudioReader> {
        check_active(alive)?;
        let reader: Box<dyn ReadAudio> = match self.inner {
            Source::Standard(s) => Box::new(reader::SymphoniaReader::new(s, id, alive)?),
            Source::WavPack(s) if id.is_none_or(|i| i == 0) => Box::new(s),
            Source::WavPack(_) => return Err(invalid("Unknown WavPack stream ID")),
        };
        Ok(AudioReader(reader))
    }
}
fn check_active(alive: &dyn Fn() -> bool) -> io::Result<()> {
    if alive() {
        Ok(())
    } else {
        Err(io::Error::new(
            io::ErrorKind::Interrupted,
            "Media request canceled",
        ))
    }
}

trait ReadAudio: Send + Sync {
    fn sample_rate(&self) -> u32;
    fn length(&self) -> FrameLength;
    fn stream_id(&self) -> u32;
    fn seek(&mut self, frame: u64) -> io::Result<()>;
    fn next_block(&mut self) -> io::Result<Option<PcmBlock<'_>>>;
    fn require_length(&mut self, alive: &dyn Fn() -> bool) -> io::Result<u64>;
}
/// Stateful worker-owned decoder. One instance has one presentation cursor.
pub struct AudioReader(Box<dyn ReadAudio>);
impl AudioReader {
    pub fn sample_rate(&self) -> u32 {
        self.0.sample_rate()
    }
    pub fn length(&self) -> FrameLength {
        self.0.length()
    }
    pub fn stream_id(&self) -> u32 {
        self.0.stream_id()
    }
    /// May scan an unindexed source. Use on a worker when an exact end is required.
    pub fn require_length(&mut self) -> io::Result<u64> {
        self.require_length_while(&|| true)
    }
    /// Discard the reader if the scan is canceled.
    pub fn require_length_while(&mut self, alive: &dyn Fn() -> bool) -> io::Result<u64> {
        check_active(alive)?;
        self.0.require_length(alive)
    }
    pub fn seek(&mut self, frame: u64) -> io::Result<()> {
        self.0.seek(frame)
    }
    pub fn next_block(&mut self) -> io::Result<Option<PcmBlock<'_>>> {
        self.0.next_block()
    }
}
