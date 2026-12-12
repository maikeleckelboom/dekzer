//! Strong content bindings for durable work. Browsing and playback retain the
//! cheaper MediaSource::open path. Verification must run on a worker.
mod digest;
mod mpeg;
mod object;
#[cfg(windows)]
mod verification_cache;

use crate::{MediaSource, check_active, invalid, unsupported};
pub use object::NativeFile;
use std::{
    fs::{File, OpenOptions},
    io::{self, Seek},
    path::{Path, PathBuf},
};

/// SHA-256 over every byte, independent of path, timestamp and file identity.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct ContainerRevision([u8; 32]);
impl ContainerRevision {
    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }
}

/// Still requires the selected stream, decoder, timeline and channel policy
/// in a computation key. The scheme is part of the persisted identity.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum AudioRevision {
    Container(ContainerRevision),
    FlacAudioV2([u8; 32]),
    PcmWaveV1([u8; 32]),
    Mp3AudioV1([u8; 32]),
}
impl AudioRevision {
    pub fn as_bytes(&self) -> &[u8; 32] {
        match self {
            Self::Container(revision) => revision.as_bytes(),
            Self::FlacAudioV2(bytes) | Self::PcmWaveV1(bytes) | Self::Mp3AudioV1(bytes) => bytes,
        }
    }
    pub fn scheme(&self) -> &'static str {
        match self {
            Self::Container(_) => "container-sha256-v1",
            Self::FlacAudioV2(_) => "flac-audio-sha256-v2",
            Self::PcmWaveV1(_) => "pcm-wave-sha256-v1",
            Self::Mp3AudioV1(_) => "mp3-audio-sha256-v1",
        }
    }
}

fn open_source(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // The pin excludes both existing and future write/delete handles.
        options.share_mode(1);
    }
    let file = options.open(path)?;
    if !file.metadata()?.is_file() {
        return Err(unsupported("Verification requires a regular file"));
    }
    Ok(file)
}

struct VerifiedFile {
    file: File,
    #[cfg(windows)]
    stream: Option<std::sync::Arc<verification_cache::StreamKey>>,
    revision: Option<ContainerRevision>,
    audio: AudioRevision,
}

/// A worker-scoped read lease. On Windows the original handle denies
/// writes/deletion. Elsewhere readers consume a private snapshot. Drop the
/// lease after committing the artifact and retain only its revision.
pub struct VerifiedSource {
    lease: VerifiedAudio,
    revision: ContainerRevision,
}

/// Read-only audio binding for transient waveform work. This lease cannot
/// identify a container or commit a durable source binding.
pub struct VerifiedAudio {
    path: PathBuf,
    object: Option<NativeFile>,
    #[cfg(windows)]
    pin: std::sync::Arc<VerifiedFile>,
    #[cfg(not(windows))]
    pin: VerifiedFile,
    #[cfg(not(windows))]
    snapshot: tempfile::NamedTempFile,
}

impl VerifiedSource {
    pub fn open(path: &Path) -> io::Result<Self> {
        Self::open_while(path, &|| true)
    }
    pub fn open_while(path: &Path, alive: &dyn Fn() -> bool) -> io::Result<Self> {
        Self::open_bounded_while(path, u64::MAX, alive)
    }

    /// Check the opened object's length before hashing or snapshotting it.
    pub fn open_bounded_while(
        path: &Path,
        max_bytes: u64,
        alive: &dyn Fn() -> bool,
    ) -> io::Result<Self> {
        let lease = VerifiedAudio::acquire(path, max_bytes, false, alive)?;
        let revision = lease
            .pin
            .revision
            .ok_or_else(|| invalid("Missing container digest"))?;
        Ok(Self { lease, revision })
    }
    /// Absolute locator checked against the pinned object at publication.
    pub fn path(&self) -> &Path {
        &self.lease.path
    }
    pub fn revision(&self) -> ContainerRevision {
        self.revision
    }
    pub fn audio_revision(&self) -> AudioRevision {
        self.lease.audio_revision()
    }
    pub fn object(&self) -> Option<NativeFile> {
        self.lease.object()
    }
    pub fn reader(&self) -> io::Result<File> {
        self.lease.reader()
    }
    pub fn media_source(&self) -> io::Result<MediaSource> {
        MediaSource::from_file(self.reader()?)
    }
    /// Check the locator immediately before committing a binding. The commit
    /// also needs its owning catalog/request generation and active attempt.
    pub fn revalidate(&self) -> io::Result<()> {
        self.revalidate_while(&|| true)
    }
    pub fn revalidate_while(&self, alive: &dyn Fn() -> bool) -> io::Result<()> {
        self.lease.revalidate_while(alive)
    }
}

impl VerifiedAudio {
    pub fn open_while(path: &Path, alive: &dyn Fn() -> bool) -> io::Result<Self> {
        Self::acquire(path, u64::MAX, true, alive)
    }
    fn acquire(
        path: &Path,
        max_bytes: u64,
        audio_only: bool,
        alive: &dyn Fn() -> bool,
    ) -> io::Result<Self> {
        check_active(alive)?;
        let path = std::path::absolute(path)?;
        let file = open_source(&path)?;
        if file.metadata()?.len() > max_bytes {
            return Err(unsupported(
                "Source exceeds the requested verification byte limit",
            ));
        }
        let object = NativeFile::of(&file);
        #[cfg(not(windows))]
        let (snapshot, pin) = {
            use std::io::{Read, Write};
            const MAX_SNAPSHOT: u64 = 8 << 30;
            let mut file = file;
            let size = file.metadata()?.len();
            if size > MAX_SNAPSHOT.min(max_bytes) {
                return Err(unsupported("Verified snapshot exceeds its storage limit"));
            }
            let mut snapshot = tempfile::NamedTempFile::new()?;
            let mut buffer = vec![0; 128 << 10];
            let mut remaining = size;
            while remaining != 0 {
                check_active(alive)?;
                let count = remaining.min(buffer.len() as u64) as usize;
                file.read_exact(&mut buffer[..count])?;
                snapshot.write_all(&buffer[..count])?;
                remaining -= count as u64;
            }
            snapshot.as_file_mut().rewind()?;
            // Reopening without a Windows stream key needs the full digest.
            let _ = audio_only;
            let (revision, audio) = digest::revisions(snapshot.as_file(), false, alive)?;
            (
                snapshot,
                VerifiedFile {
                    file,
                    revision,
                    audio,
                },
            )
        };
        #[cfg(windows)]
        let pin = verification_cache::verify(file, object.is_some(), audio_only, alive)?;
        let source = Self {
            path,
            object,
            pin,
            #[cfg(not(windows))]
            snapshot,
        };
        source.revalidate_while(alive)?;
        Ok(source)
    }
    pub fn audio_revision(&self) -> AudioRevision {
        self.pin.audio
    }
    pub fn object(&self) -> Option<NativeFile> {
        self.object
    }
    fn reopen(&self, alive: &dyn Fn() -> bool) -> io::Result<File> {
        let current = open_source(&self.path)?;
        if NativeFile::of(&current) != self.object {
            return Err(invalid("Source location now names another object"));
        }
        #[cfg(windows)]
        if let Some(stream) = &self.pin.stream
            && let Some(reopened) = verification_cache::StreamKey::of(&current)
        {
            if stream.as_ref() != &reopened {
                return Err(invalid("Source location now names another stream"));
            }
            return Ok(current);
        }
        if self.object.is_some() && !object::same_open_object(&self.pin.file, &current)? {
            return Err(invalid("Source location now names another object"));
        }
        // Without positive stream identity, verify the reopened bytes.
        // NTFS named streams can share their base file ID.
        if self.pin.revision.is_none()
            || digest::revisions(&current, false, alive)?.0 != self.pin.revision
        {
            return Err(invalid("Source bytes changed during verification"));
        }
        Ok(current)
    }
    /// An independent read-only cursor on the verified content.
    pub fn reader(&self) -> io::Result<File> {
        #[cfg(windows)]
        {
            let mut reader = self.reopen(&|| true)?;
            reader.rewind()?;
            Ok(reader)
        }
        #[cfg(not(windows))]
        {
            let file = File::open(self.snapshot.path())?;
            if same_file::Handle::from_file(file.try_clone()?)?
                != same_file::Handle::from_file(self.snapshot.as_file().try_clone()?)?
            {
                return Err(invalid("Verified snapshot replaced"));
            }
            Ok(file)
        }
    }
    pub fn revalidate_while(&self, alive: &dyn Fn() -> bool) -> io::Result<()> {
        check_active(alive)?;
        self.reopen(alive)?;
        Ok(())
    }
}

#[cfg(all(test, windows))]
mod reuse_tests;
