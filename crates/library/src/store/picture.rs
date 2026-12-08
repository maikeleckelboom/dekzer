//! Verified sources of artwork images: an image file, or a picture embedded
//! in a native FLAC container. Encoded image revisions are independent from
//! the containing audio revision. Only observed native FLAC descriptors can
//! open an embedded payload.
use super::artwork_edits::{PinState, hex};
use anyhow::{Context, Result, ensure};
use media_core::{FlacPicture, VerifiedSource};
use std::path::{Path, PathBuf};

const SCHEME: &str = "dekzer-flac-picture://";

#[derive(Clone, Debug)]
pub struct PictureLocator {
    pub file: i64,
    ordinal: u32,
    container: String,
    audio_scheme: String,
    audio: String,
}
impl PictureLocator {
    pub fn new(file: i64, source: &VerifiedSource, picture: &FlacPicture) -> Self {
        Self {
            file,
            ordinal: picture.ordinal,
            container: hex(source.revision().as_bytes()),
            audio_scheme: source.audio_revision().scheme().into(),
            audio: hex(source.audio_revision().as_bytes()),
        }
    }
    pub fn encode(&self) -> String {
        format!(
            "{SCHEME}{}/{}/{}/{}/{}",
            self.file, self.container, self.audio_scheme, self.audio, self.ordinal
        )
    }
    #[cfg(any(test, feature = "test-support"))]
    pub fn ordinal(&self) -> u32 {
        self.ordinal
    }
    #[cfg(any(test, feature = "test-support"))]
    pub fn with_audio_scheme(mut self, scheme: &str) -> Self {
        self.audio_scheme = scheme.into();
        self
    }
    pub fn parse(path: &Path) -> Result<Option<Self>> {
        let Some(rest) = path.to_str().and_then(|s| s.strip_prefix(SCHEME)) else {
            return Ok(None);
        };
        let mut fields = rest.split('/');
        let mut next = || fields.next().context("Incomplete FLAC picture locator");
        let file = next()?.parse::<i64>()?;
        let container = next()?.to_owned();
        let audio_scheme = next()?.to_owned();
        let audio = next()?.to_owned();
        let ordinal = next()?.parse::<u32>()?;
        let hash = |s: &str| {
            s.len() == 64
                && s.bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        };
        ensure!(
            file > 0
                && fields.next().is_none()
                && hash(&container)
                && hash(&audio)
                && (1..=64).contains(&audio_scheme.len())
                && audio_scheme
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-'),
            "Invalid FLAC picture locator"
        );
        let locator = Self {
            file,
            ordinal,
            container,
            audio_scheme,
            audio,
        };
        ensure!(
            path.to_str() == Some(locator.encode().as_str()),
            "FLAC picture locator is not canonical"
        );
        Ok(Some(locator))
    }
}

pub struct VerifiedImage {
    source: VerifiedSource,
    picture: Option<FlacPicture>,
    digest: [u8; 32],
}
impl VerifiedImage {
    pub fn source(&self) -> &VerifiedSource {
        &self.source
    }
    /// The embedded picture, when the image is not a file of its own.
    pub fn embedded_picture(&self) -> Option<&FlacPicture> {
        self.picture.as_ref()
    }
    /// An unedited, observed ordinal is meaningful only on the exact container.
    pub fn observed_picture(
        path: &Path,
        locator: &PictureLocator,
        active: &dyn Fn() -> bool,
    ) -> Result<Self> {
        let source = VerifiedSource::open_while(path, active)?;
        ensure!(
            locator.container == hex(source.revision().as_bytes()),
            "Embedded artwork inventory changed"
        );
        let picture = source
            .flac_pictures(active)?
            .into_iter()
            .find(|p| p.ordinal == locator.ordinal)
            .context("Missing embedded picture ordinal")?;
        ensure!(
            picture.mime != "-->",
            "A linked FLAC picture has no embedded image payload"
        );
        let digest = source.open_flac_picture(&picture)?.digest(active)?;
        source.revalidate_while(active)?;
        Ok(Self {
            source,
            picture: Some(picture),
            digest,
        })
    }

    pub fn current_picture_location(&self, file: i64) -> Option<PathBuf> {
        self.picture
            .as_ref()
            .map(|p| PictureLocator::new(file, &self.source, p).encode().into())
    }

    pub fn digest(&self) -> &[u8; 32] {
        &self.digest
    }
    pub fn external(source: VerifiedSource) -> Self {
        Self {
            digest: *source.revision().as_bytes(),
            picture: None,
            source,
        }
    }
    #[cfg(any(test, feature = "test-support"))]
    pub fn embedded(path: &Path, locator: &PictureLocator, wanted: &str) -> Result<Self> {
        Self::embedded_while(path, locator, wanted, &|| true)
    }
    pub fn embedded_while(
        path: &Path,
        locator: &PictureLocator,
        wanted: &str,
        active: &dyn Fn() -> bool,
    ) -> Result<Self> {
        let source = VerifiedSource::open_while(path, active)?;
        let exact = locator.container == hex(source.revision().as_bytes());
        ensure!(
            exact
                || (locator.audio_scheme == source.audio_revision().scheme()
                    && locator.audio == hex(source.audio_revision().as_bytes())),
            PinState::Changed
        );
        let pictures = source.flac_pictures(active)?;
        let mut found = None;
        let mut bytes = 0u64;
        for p in pictures {
            if exact && p.ordinal != locator.ordinal {
                continue;
            }
            bytes += u64::from(p.encoded_length());
            ensure!(
                bytes <= 64 << 20,
                "Picture reassociation exceeds its byte budget"
            );
            let digest = source.open_flac_picture(&p)?.digest(active)?;
            if hex(&digest) == wanted {
                ensure!(found.is_none(), PinState::Ambiguous);
                found = Some((p, digest));
            }
        }
        let (picture, digest) = found.context("Selected embedded artwork is unavailable")?;
        ensure!(
            picture.mime != "-->",
            "A linked FLAC picture has no embedded image payload"
        );
        source.revalidate_while(active)?;
        Ok(Self {
            source,
            picture: Some(picture),
            digest,
        })
    }
    pub fn range(&self) -> Result<(std::fs::File, u64, u64)> {
        if let Some(picture) = &self.picture {
            return Ok(self.source.open_flac_picture(picture)?.into_range());
        }
        let file = self.source.reader()?;
        let length = file.metadata()?.len();
        Ok((file, 0, length))
    }
    pub fn revalidate(&self) -> std::io::Result<()> {
        self.source.revalidate()
    }
    pub fn revalidate_while(&self, active: &dyn Fn() -> bool) -> std::io::Result<()> {
        self.source.revalidate_while(active)
    }
}
