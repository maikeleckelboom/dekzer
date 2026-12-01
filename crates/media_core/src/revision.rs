//! Strong content bindings for durable work. Browsing and playback retain the
//! cheaper MediaSource::open path. Verification must run on a worker.
mod digest;
#[cfg(windows)]
mod journal;
mod object;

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
    FlacAudioV1([u8; 32]),
    PcmWaveV1([u8; 32]),
}
impl AudioRevision {
    pub fn as_bytes(&self) -> &[u8; 32] {
        match self {
            Self::Container(revision) => revision.as_bytes(),
            Self::FlacAudioV1(bytes) | Self::PcmWaveV1(bytes) => bytes,
        }
    }
    pub fn scheme(&self) -> &'static str {
        match self {
            Self::Container(_) => "container-sha256-v1",
            Self::FlacAudioV1(_) => "flac-audio-sha256-v1",
            Self::PcmWaveV1(_) => "pcm-wave-sha256-v1",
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

/// A worker-scoped read lease. On Windows the original handle denies
/// writes/deletion. Elsewhere readers consume a private snapshot. Drop the
/// lease after committing the artifact and retain only its revision.
pub struct VerifiedSource {
    path: PathBuf,
    file: File,
    object: NativeFile,
    revision: ContainerRevision,
    audio: AudioRevision,
    #[cfg(not(windows))]
    snapshot: tempfile::NamedTempFile,
}

impl VerifiedSource {
    pub fn open(path: &Path) -> io::Result<Self> {
        Self::open_while(path, &|| true)
    }
    pub fn open_while(path: &Path, alive: &dyn Fn() -> bool) -> io::Result<Self> {
        check_active(alive)?;
        let path = std::path::absolute(path)?;
        let mut file = open_source(&path)?;
        let object = NativeFile::of(&file)
            .ok_or_else(|| unsupported("Opened file identity is unavailable"))?;
        #[cfg(not(windows))]
        let mut snapshot = {
            use std::io::{Read, Write};
            const MAX_SNAPSHOT: u64 = 8 << 30;
            let size = file.metadata()?.len();
            if size > MAX_SNAPSHOT {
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
            snapshot
        };
        #[cfg(windows)]
        let input = &mut file;
        #[cfg(not(windows))]
        let input = snapshot.as_file_mut();
        input.rewind()?;
        #[cfg(windows)]
        let (revision, audio) = journal::revisions(input, object, alive)?;
        #[cfg(not(windows))]
        let (revision, audio) = digest::revisions(input, alive)?;
        let source = Self {
            path,
            file,
            object,
            revision,
            audio,
            #[cfg(not(windows))]
            snapshot,
        };
        source.revalidate_while(alive)?;
        Ok(source)
    }
    /// Absolute locator checked against the pinned object at publication.
    pub fn path(&self) -> &Path {
        &self.path
    }
    pub fn revision(&self) -> ContainerRevision {
        self.revision
    }
    pub fn audio_revision(&self) -> AudioRevision {
        self.audio
    }
    pub fn object(&self) -> NativeFile {
        self.object
    }
    fn reopen(&self) -> io::Result<File> {
        let current = open_source(&self.path)?;
        if NativeFile::of(&current) != Some(self.object)
            || !object::same_open_object(&self.file, &current)?
        {
            return Err(invalid("Source location now names another object"));
        }
        Ok(current)
    }
    /// An independent read-only cursor on the verified content.
    pub fn reader(&self) -> io::Result<File> {
        #[cfg(windows)]
        return self.reopen();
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
    pub fn media_source(&self) -> io::Result<MediaSource> {
        MediaSource::from_file(self.reader()?)
    }
    /// Check the locator immediately before committing a binding. The commit
    /// also needs its owning catalog/request generation and active attempt.
    pub fn revalidate(&self) -> io::Result<()> {
        self.revalidate_while(&|| true)
    }
    pub fn revalidate_while(&self, alive: &dyn Fn() -> bool) -> io::Result<()> {
        check_active(alive)?;
        let current = self.reopen()?;
        #[cfg(not(windows))]
        if digest::revisions(&current, alive)?.0 != self.revision {
            return Err(invalid("Source bytes changed during verification"));
        }
        #[cfg(windows)]
        drop(current);
        Ok(())
    }
}
