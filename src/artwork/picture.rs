//! Encoded image revisions are independent from the containing audio revision.
//! Only observed native FLAC descriptors can open an embedded payload.
use crate::store::artwork_edits::hex;
use anyhow::{Context, Result, bail, ensure};
use media_core::{FlacPicture, VerifiedSource};
use std::path::{Path, PathBuf};

const SCHEME: &str = "dekzer-flac-picture://";

#[derive(Clone, Debug)]
pub(crate) struct PictureLocator {
    pub file: i64,
    ordinal: u32,
    container: String,
    audio_scheme: String,
    audio: String,
}
impl PictureLocator {
    fn new(file: i64, source: &VerifiedSource, picture: &FlacPicture) -> Self {
        Self {
            file,
            ordinal: picture.ordinal,
            container: hex(source.revision().as_bytes()),
            audio_scheme: source.audio_revision().scheme().into(),
            audio: hex(source.audio_revision().as_bytes()),
        }
    }
    fn encode(&self) -> String {
        format!(
            "{SCHEME}{}/{}/{}/{}/{}",
            self.file, self.container, self.audio_scheme, self.audio, self.ordinal
        )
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

pub(crate) struct VerifiedImage {
    source: VerifiedSource,
    picture: Option<FlacPicture>,
    digest: [u8; 32],
}
impl VerifiedImage {
    pub(crate) fn source(&self) -> &VerifiedSource {
        &self.source
    }
    /// An unedited, observed ordinal is meaningful only on the exact container.
    pub(super) fn observed_picture(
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

    pub(super) fn current_picture_location(&self, file: i64) -> Option<PathBuf> {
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
    #[cfg(test)]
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
            crate::store::artwork_edits::PinState::Changed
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
                ensure!(
                    found.is_none(),
                    crate::store::artwork_edits::PinState::Ambiguous
                );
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
    pub(super) fn range(&self) -> Result<(std::fs::File, u64, u64)> {
        if let Some(picture) = &self.picture {
            return Ok(self.source.open_flac_picture(picture)?.into_range());
        }
        let file = self.source.reader()?;
        let length = file.metadata()?.len();
        Ok((file, 0, length))
    }
    pub fn thumbnail(
        &self,
        edge: u32,
        active: &dyn Fn() -> bool,
        cache: Option<&mut crate::cache::Cache>,
    ) -> Option<image::DynamicImage> {
        if let Some(pixels) = cache
            .as_ref()
            .and_then(|c| c.thumbnail(self.digest(), edge))
        {
            self.revalidate_while(active).ok()?;
            if let Some(d) = crate::diagnostics::get() {
                d.cover_rehydrated
                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }
            return Some(pixels.into());
        }
        let (file, start, len) = self.range().ok()?;
        super::count_thumbnail_decode();
        let image = artwork_image::from_range_while(file, start, len, edge, active)?;
        self.revalidate_while(active).ok()?;
        if let Some(c) = cache {
            let rgba = image.into_rgba8();
            let _ = c.store_thumbnail(self.digest(), edge, &rgba);
            return Some(rgba.into());
        }
        Some(image)
    }
    pub fn revalidate(&self) -> std::io::Result<()> {
        self.source.revalidate()
    }
    pub(super) fn revalidate_while(&self, active: &dyn Fn() -> bool) -> std::io::Result<()> {
        self.source.revalidate_while(active)
    }
}

/// An edited FLAC uses its effective front roles. Unedited files stay on the
/// compact tag-reader path and need no container verification.
pub(super) fn corrected_thumbnail(
    roles: &[super::cover::PictureRole],
    edge: u32,
    active: &dyn Fn() -> bool,
) -> Option<Option<image::DynamicImage>> {
    use crate::store::artwork_edits::OwnerKind;
    if roles.len() > 32 {
        return Some(None);
    }
    let mut verified = None;
    let mut corrections = std::collections::HashMap::new();
    for role in roles {
        let Ok(image) = role.pin.open(active) else {
            continue;
        };
        let revision = *image.source().revision().as_bytes();
        if verified
            .as_ref()
            .is_some_and(|(current, _)| *current != revision)
        {
            return Some(None);
        }
        let picture = image
            .picture
            .as_ref()
            .expect("verified embedded occurrence");
        corrections
            .entry((role.pin.owner_kind(), picture.ordinal))
            .and_modify(|role| *role = None)
            .or_insert(Some(role.front));
        verified = Some((revision, image));
    }
    let (_, image) = verified.filter(|_| corrections.values().any(Option::is_some))?;
    let picture = (|| {
        let source = image.source();
        let pictures = source.flac_pictures(active).ok()?;
        let mut fronts = pictures.iter().filter(|picture| {
            (picture.mime.eq_ignore_ascii_case("image/jpeg")
                || picture.mime.eq_ignore_ascii_case("image/png"))
                && [OwnerKind::Disc, OwnerKind::Release]
                    .into_iter()
                    .find_map(|owner| {
                        corrections
                            .get(&(owner, picture.ordinal))
                            .copied()
                            .flatten()
                    })
                    .unwrap_or(picture.picture_type == 3)
        });
        let front = fronts.next()?;
        if fronts.next().is_some() {
            return None;
        }
        let (file, offset, length) = source.open_flac_picture(front).ok()?.into_range();
        super::count_thumbnail_decode();
        let pixels = artwork_image::from_range_while(file, offset, length, edge, active)?;
        image.revalidate_while(active).ok()?;
        Some(pixels)
    })();
    Some(picture)
}

#[derive(Clone, Debug, serde::Serialize)]
pub(crate) struct Descriptor {
    pub file: Option<i64>,
    pub ordinal: u32,
    pub picture_type: u32,
    pub inferred_role: crate::release::artwork::Role,
    pub mime: String,
    pub description: String,
    #[serde(skip)]
    pub dimensions: Option<(u32, u32)>,
    pub declared_width: u32,
    pub declared_height: u32,
    pub encoded_length: u32,
    pub location: Option<String>,
    pub verified_sha256: Option<String>,
}
pub(crate) fn inspect(
    args: impl IntoIterator<Item = std::ffi::OsString>,
) -> Result<Vec<Descriptor>> {
    let mut args = args.into_iter();
    let mode = args.next().context("Expected file or catalog")?;
    let path = PathBuf::from(
        args.next()
            .context("Expected a native FLAC or catalog path")?,
    );
    let (path, catalog) = if mode == "file" {
        (path, None)
    } else if mode == "catalog" {
        let member = super::inspection::disc_id(args.next())?;
        let id = super::inspection::disc_id(args.next())?;
        let db = crate::store::Store::open_inventory_reader(&path)?;
        let source = db
            .picture_source(member, crate::store::musical_owners::OwnerKind::Release, id)?
            .context("Audio file is outside this release")?;
        let binding =
            db.artwork_binding(member, crate::store::musical_owners::OwnerKind::Release)?;
        (source, Some((db, member, binding, id)))
    } else {
        bail!("Expected file or catalog")
    };
    let ordinal = args
        .next()
        .map(|n| n.to_string_lossy().parse::<u32>())
        .transpose()?;
    ensure!(
        args.next().is_none(),
        "Unexpected picture inventory argument"
    );
    let id = catalog.as_ref().map(|(_, _, _, id)| *id);
    let descriptors = enumerate(&path, id, ordinal, &|| true, |source| {
        if let Some((db, member, binding, id)) = &catalog {
            db.check_picture_source(*member, binding.kind, *id, source)?;
        }
        Ok(())
    })?;
    if let Some((db, member, binding, _)) = catalog {
        ensure!(
            db.artwork_binding(member, binding.kind)? == binding,
            "Picture owner changed"
        );
    }
    Ok(descriptors)
}

pub(super) fn enumerate(
    path: &Path,
    id: Option<i64>,
    ordinal: Option<u32>,
    active: &dyn Fn() -> bool,
    check: impl FnOnce(&VerifiedSource) -> Result<()>,
) -> Result<Vec<Descriptor>> {
    // Reject unsupported containers cheaply, then check the verified handle again.
    use std::io::Read;
    let mut magic = [0; 4];
    std::fs::File::open(path)?.read_exact(&mut magic)?;
    ensure!(magic == *b"fLaC", "Picture inventory requires native FLAC");
    let source = VerifiedSource::open_while(path, active)?;
    check(&source)?;
    let pics = source.flac_pictures(active)?;
    ensure!(
        ordinal.is_none_or(|n| (n as usize) < pics.len()),
        "Missing picture ordinal"
    );
    let mut out = Vec::new();
    for p in pics {
        let location = id.map(|id| PictureLocator::new(id, &source, &p).encode());
        let verified_sha256 = if ordinal == Some(p.ordinal) {
            Some(hex(&source.open_flac_picture(&p)?.digest(active)?))
        } else {
            None
        };
        let dimensions = if p.mime.eq_ignore_ascii_case("image/png")
            || p.mime.eq_ignore_ascii_case("image/jpeg")
        {
            let (file, offset, length) = source.open_flac_picture(&p)?.into_range();
            artwork_image::dimensions(file, offset, length, active)
        } else {
            None
        };
        out.push(Descriptor {
            dimensions,
            file: id,
            inferred_role: match p.picture_type {
                3 => crate::release::artwork::Role::FrontCover,
                4 => crate::release::artwork::Role::Back,
                6 => crate::release::artwork::Role::DiscLabel,
                _ => crate::release::artwork::Role::Unclassified,
            },
            encoded_length: p.encoded_length(),
            ordinal: p.ordinal,
            picture_type: p.picture_type,
            mime: p.mime,
            description: p.description,
            declared_width: p.declared_width,
            declared_height: p.declared_height,
            location,
            verified_sha256,
        });
    }
    source.revalidate_while(active)?;
    Ok(out)
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::{Store, index_root, musical_owners::OwnerKind};
    use std::{ffi::OsString, fs, io::Cursor};

    fn image(color: u8) -> Vec<u8> {
        let mut bytes = Cursor::new(Vec::new());
        image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(32, 16, image::Rgb([color; 3])))
            .write_to(&mut bytes, image::ImageFormat::Png)
            .unwrap();
        bytes.into_inner()
    }
    fn with_pictures(ordered: &[(u32, &[u8])]) -> Vec<u8> {
        let mut b = include_bytes!("../../crates/media_core/tests/fixtures/impulses.flac").to_vec();
        let mut at = 4;
        loop {
            let last = b[at] & 128 != 0;
            let len = u32::from_be_bytes([0, b[at + 1], b[at + 2], b[at + 3]]) as usize;
            b[at] &= 127;
            at += 4 + len;
            if last {
                break;
            }
        }
        let audio = b.split_off(at);
        for (i, (role, image)) in ordered.iter().enumerate() {
            let mut pic = role.to_be_bytes().to_vec();
            for text in [b"image/png".as_slice(), b""] {
                pic.extend((text.len() as u32).to_be_bytes());
                pic.extend(text)
            }
            for n in [0, 100, 24, 0, image.len() as u32] {
                pic.extend(n.to_be_bytes())
            }
            pic.extend(*image);
            b.push(6 | if i + 1 == ordered.len() { 128 } else { 0 });
            b.extend(&(pic.len() as u32).to_be_bytes()[1..]);
            b.extend(pic);
        }
        b.extend(audio);
        b
    }

    #[test]
    fn mixed_gallery_opens_each_backing_file_on_demand_and_renders_the_selected_ordinal()
    -> Result<()> {
        use crate::artwork::{edition::Edition, gallery::Gallery};
        let temp = tempfile::tempdir()?;
        let root = temp.path().join("Album");
        fs::create_dir(&root)?;
        fs::write(root.join("front.png"), image(70))?;
        for (n, color) in [(1, 21), (2, 92)] {
            fs::write(
                root.join(format!("disc{n}.flac")),
                with_pictures(&[(3, &image(color)), (4, &image(color + 1))]),
            )?;
        }
        fs::write(
            root.join("album.cue"),
            "TITLE \"Album\"\nFILE \"disc1.flac\" WAVE\nTRACK 01 AUDIO\nINDEX 01 00:00:00\nFILE \"disc2.flac\" WAVE\nTRACK 02 AUDIO\nINDEX 01 00:00:00\n",
        )?;
        let db = temp.path().join("library.sqlite3");
        let mut store = Store::open(&db)?;
        let collection = store.add_root(&root)?;
        index_root(&mut store, collection, None, &|| true, &mut |_| {})?;
        let album = store.albums(Some(collection), "")?[0].id;
        let mut gallery = Gallery::open(&db, album, OwnerKind::Release, &|| true)?;
        assert_eq!(gallery.assets.len(), 1);
        let files: Vec<_> = gallery.picture_files().map(|f| f.id.unwrap()).collect();
        assert_eq!(files.len(), 2);
        for id in files {
            gallery = gallery.with_pictures(id, &|| true)?;
            assert_eq!(gallery.assets.len(), 1 + 2 * gallery.enumerated_files.len());
        }
        let gallery = std::sync::Arc::new(gallery);
        assert!(Edition::new(gallery.clone(), &|| false).is_err());
        let edition = Edition::new(gallery, &|| true)?;
        for item in &edition.items {
            let Some(locator) = PictureLocator::parse(&item.path)? else {
                continue;
            };
            let source = edition
                .gallery
                .picture_files()
                .find(|f| f.id == Some(locator.file))
                .unwrap();
            let base = if source.path.ends_with("disc1.flac") {
                21
            } else {
                92
            };
            let thumb = item
                .thumbnail
                .as_ref()
                .unwrap()
                .render(32, &|| true, None)
                .unwrap()
                .to_rgb8();
            assert_eq!(thumb.get_pixel(0, 0).0, [base + locator.ordinal as u8; 3]);
        }
        Ok(())
    }

    #[test]
    fn embedded_primary_is_scoped_to_its_catalog_file_and_reconnects_only_unique_verified_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let music = dir.path().join("music");
        fs::create_dir(&music).unwrap();
        let file = music.join("disc.flac");
        let back = image(15);
        let front = image(210);
        fs::write(&file, with_pictures(&[(4, &back), (3, &front)])).unwrap();
        fs::write(music.join("track.cue"),"TITLE \"A\"\nFILE \"disc.flac\" WAVE\nTRACK 01 AUDIO\n TITLE \"One\"\n INDEX 01 00:00:00\n").unwrap();
        let db = dir.path().join("library.sqlite3");
        let mut store = Store::open(&db).unwrap();
        let root = store.add_root(&music).unwrap();
        index_root(&mut store, root, None, &|| true, &mut |_| {}).unwrap();
        let album = store.albums(Some(root), "").unwrap().remove(0).id;
        let sources = store.picture_sources(album).unwrap();
        assert_eq!(sources.files.len(), 1);
        let id = sources.files[0].id.unwrap();
        let args = [
            OsString::from("catalog"),
            db.as_os_str().into(),
            album.to_string().into(),
            id.to_string().into(),
            "1".into(),
        ];
        let descriptors = inspect(args).unwrap();
        assert_eq!(descriptors.len(), 2);
        assert_eq!(descriptors[0].dimensions, Some((32, 16)));
        assert_eq!(descriptors[0].declared_width, 0);
        assert!(descriptors[0].verified_sha256.is_none());
        let target = &descriptors[1];
        assert_eq!(target.picture_type, 3);
        let location = target.location.as_ref().unwrap();
        let digest = target.verified_sha256.as_ref().unwrap();
        for kind in [OwnerKind::Release, OwnerKind::Disc] {
            let binding = store.artwork_binding(album, kind).unwrap();
            let json = serde_json::json!({"binding":binding,"change":{"operation":"select","path":location,"digest":digest}});
            super::super::inspection::edit([
                db.as_os_str().into(),
                album.to_string().into(),
                json.to_string().into(),
            ])
            .unwrap();
        }
        let plan = super::super::cover::album_plan(
            &store,
            &db,
            album,
            super::super::cover::View::Disc,
            0,
            &|| true,
        )
        .unwrap();
        assert_eq!(plan.explicit.len(), 2);
        for cover in plan.explicit {
            let crate::artwork::ThumbnailSource::Pinned { pin, .. } = cover else {
                panic!("Expected an embedded cover pin")
            };
            assert_eq!(pin.digest, *digest);
            assert_eq!(pin.picture_source.as_deref(), Some(file.as_path()));
            assert!(pin.thumbnail(64, &|| true, None).is_some());
        }
        let loc = PictureLocator::parse(Path::new(location)).unwrap().unwrap();
        let mut previous = loc.clone();
        previous.audio_scheme = "earlier-audio-scheme".into();
        assert!(VerifiedImage::embedded(&file, &previous, digest).is_ok());
        assert!(
            VerifiedImage::embedded(&file, &loc, digest)
                .unwrap()
                .thumbnail(64, &|| true, None)
                .is_some()
        );
        fs::write(&file, with_pictures(&[(3, &front), (4, &back)])).unwrap();
        {
            use super::super::gallery::Gallery;
            use crate::store::artwork_edits::{Change, EditRequest};
            let gallery = Gallery::open(&db, album, OwnerKind::Release, &|| true)
                .unwrap()
                .with_pictures(id, &|| true)
                .unwrap();
            let recovered = gallery
                .assets
                .iter()
                .find(|a| a.edit.as_ref().is_some_and(|e| e.is_cover))
                .unwrap();
            assert_ne!(recovered.path, recovered.edit.as_ref().unwrap().path);
            gallery
                .commit(
                    &EditRequest {
                        binding: gallery.binding.clone().unwrap(),
                        change: Change::SetRole {
                            path: recovered.path.clone(),
                            digest: digest.clone(),
                            role: crate::release::artwork::Role::BookletFront,
                        },
                    },
                    &|| true,
                )
                .unwrap();
            let refreshed = gallery.refresh_edits(&|| true).unwrap();
            assert!(refreshed.detached_edits.is_empty());
            assert_eq!(refreshed.booklet.len(), 1);
            assert!(
                refreshed.assets[refreshed.booklet[0]]
                    .edit
                    .as_ref()
                    .unwrap()
                    .is_cover
            );
            let plan = super::super::cover::album_plan(
                &store,
                &db,
                album,
                super::super::cover::View::Disc,
                1,
                &|| true,
            )
            .unwrap();
            assert!(plan.explicit[0].render(64, &|| true, None).is_some());
            assert!(
                plan.embedded(&file, 1).render(64, &|| true, None).is_none(),
                "The corrected booklet role must exclude the picture from automatic fronts"
            );
        }
        assert!(VerifiedImage::embedded(&file, &previous, digest).is_err());
        assert!(
            VerifiedImage::embedded(&file, &loc, digest)
                .unwrap()
                .thumbnail(64, &|| true, None)
                .is_some()
        );
        // A byte-identical physical copy with its own catalog file ID remains outside this owner.
        let other = dir.path().join("other");
        fs::create_dir(&other).unwrap();
        fs::copy(&file, other.join("disc.flac")).unwrap();
        fs::copy(music.join("track.cue"), other.join("track.cue")).unwrap();
        let other_root = store.add_root(&other).unwrap();
        index_root(&mut store, other_root, None, &|| true, &mut |_| {}).unwrap();
        let other_album = store.albums(Some(other_root), "").unwrap().remove(0).id;
        assert!(
            store
                .picture_source(other_album, OwnerKind::Release, id)
                .unwrap()
                .is_none()
        );
        let mut changed_audio = with_pictures(&[(3, &front), (4, &back)]);
        *changed_audio.last_mut().unwrap() ^= 1;
        fs::write(&file, changed_audio).unwrap();
        assert!(VerifiedImage::embedded(&file, &loc, digest).is_err());
        assert!(
            super::super::gallery::Gallery::open(&db, album, OwnerKind::Release, &|| true)
                .unwrap()
                .with_pictures(id, &|| true)
                .is_err()
        );
        assert!(
            inspect([
                OsString::from("catalog"),
                db.as_os_str().into(),
                album.to_string().into(),
                id.to_string().into()
            ])
            .is_err()
        );
        fs::write(&file, with_pictures(&[(3, &front), (3, &front)])).unwrap();
        assert!(VerifiedImage::embedded(&file, &loc, digest).is_err());
    }
}
