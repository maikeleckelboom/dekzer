//! Presentation of existing compact products for the catalog's known audio.
use crate::{
    Coordinator, CueSpan, Output, Target, spectral, store,
    target::{Spec, Stream},
};
use anyhow::{Result, ensure};
use rusqlite::{OptionalExtension, params};
use std::{
    collections::{HashMap, VecDeque},
    sync::Arc,
};
use waveform_core::thumbnail::Thumbnail;

pub const PREVIEW_WINDOW: usize = 128;
const RESIDENT_PREVIEWS: usize = 256;

/// Catalog observation of the default audio stream and an authored interval.
/// This cannot be submitted for analysis or used to open media.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct CatalogPreview {
    scheme: String,
    audio: [u8; 32],
    span: CueSpan,
}

impl CatalogPreview {
    /// Reconstruct the verified interval of a personal edit from the current
    /// catalog observation, even when the analysis store is entirely empty.
    /// The caller must compare the resulting binding to the saved digest.
    pub fn music_basis(
        &self,
        id: u32,
        rate: u32,
        frames: u64,
    ) -> Result<Option<crate::MusicSummary>> {
        let stream = Stream {
            scheme: self.scheme.clone(),
            audio: self.audio,
            id,
            rate,
            frames,
        };
        let Ok(spec) = stream.span(self.span) else {
            return Ok(None);
        };
        Ok(Some(crate::MusicSummary::empty(&spec)?))
    }

    pub fn new(scheme: &str, audio: [u8; 32], span: CueSpan) -> Self {
        Self {
            scheme: scheme.into(),
            audio,
            span,
        }
    }
}

#[derive(Default)]
pub struct PreviewReads {
    pub resident_hits: u64,
    pub products: u64,
    pub bytes: u64,
    pub resident_entries: usize,
    pub resident_bytes: usize,
}

struct Resident {
    key: CatalogPreview,
    recipe: [u8; 32],
    thumbnail: Arc<Thumbnail>,
}

/// Resident entries are immutable copies validated at read or publication.
/// Disk reclaim does not revoke a good in-memory copy. Nothing here pins disk
/// artifacts or holds an original source handle.
#[derive(Default)]
pub(crate) struct ResidentPreviews(VecDeque<Resident>);

impl ResidentPreviews {
    fn get(&self, key: &CatalogPreview) -> Option<Arc<Thumbnail>> {
        self.0
            .iter()
            .find(|entry| &entry.key == key)
            .map(|entry| entry.thumbnail.clone())
    }

    fn touch(&mut self, key: &CatalogPreview) -> Option<Arc<Thumbnail>> {
        let index = self.0.iter().position(|entry| &entry.key == key)?;
        let item = self.0.remove(index).unwrap();
        let result = item.thumbnail.clone();
        self.0.push_back(item);
        Some(result)
    }

    fn by_recipe(&self, recipe: &[u8; 32]) -> Option<Arc<Thumbnail>> {
        self.0
            .iter()
            .find(|entry| &entry.recipe == recipe)
            .map(|entry| entry.thumbnail.clone())
    }

    fn insert(&mut self, key: &CatalogPreview, recipe: [u8; 32], thumbnail: Arc<Thumbnail>) {
        if self.touch(key).is_some() {
            return;
        }
        if self.0.len() == RESIDENT_PREVIEWS {
            self.0.pop_front();
        }
        self.0.push_back(Resident {
            key: key.clone(),
            recipe,
            thumbnail,
        });
    }

    fn measure(&self, stats: &mut PreviewReads) {
        stats.resident_entries = self.0.len();
        // A conservative payload total when two authored spans alias one recipe.
        stats.resident_bytes = self.0.iter().map(|entry| entry.thumbnail.bytes()).sum();
    }
}

/// Bounded to the keys of a single viewport read. Several chapters reuse one
/// indexed default-stream manifest even when their interval recipes differ.
pub(crate) struct CatalogManifests<'a> {
    stream: rusqlite::CachedStatement<'a>,
    known: HashMap<(String, [u8; 32]), Option<Stream>>,
}

impl<'a> CatalogManifests<'a> {
    pub fn new(db: &'a rusqlite::Connection) -> Result<Self> {
        Ok(Self {
            stream: db.prepare_cached("SELECT spec FROM jobs WHERE obsolete=0 AND json_valid(spec)
                AND json_extract(spec,'$.explicit_stream') IS NULL
                AND json_extract(spec,'$.stream.scheme')=?1 AND json_extract(spec,'$.stream.audio')=?2 LIMIT 1")?,
            known: HashMap::new(),
        })
    }

    pub fn resolve(&mut self, key: &CatalogPreview) -> Result<Option<Spec>> {
        let stream = match self.known.entry((key.scheme.clone(), key.audio)) {
            std::collections::hash_map::Entry::Occupied(e) => e.into_mut(),
            std::collections::hash_map::Entry::Vacant(e) => {
                let manifest = self
                    .stream
                    .query_row(
                        params![key.scheme, serde_json::to_string(&key.audio)?],
                        |r| r.get::<_, String>(0),
                    )
                    .optional()?;
                e.insert(
                    manifest
                        .map(|s| serde_json::from_str::<Spec>(&s))
                        .transpose()?
                        .map(|s| s.stream),
                )
            }
        };
        Ok(stream
            .as_ref()
            .and_then(|stream| stream.span(key.span).ok()))
    }
}

impl Coordinator {
    /// Match the currently verified bytes to a known default stream without
    /// opening a decoder to determine its length.
    pub fn retained_stream(
        &self,
        source: &media_core::VerifiedSource,
    ) -> Result<Option<crate::BoundSource>> {
        let audio = source.audio_revision();
        let key = CatalogPreview::new(audio.scheme(), *audio.as_bytes(), crate::CueSpan::default());
        let db = self.inner().db();
        Ok(CatalogManifests::new(&db)?
            .resolve(&key)?
            .map(|spec| crate::BoundSource::from_manifest(source, spec.stream)))
    }

    /// A nonblocking resident lookup for the renderer. The worker serves misses.
    pub fn resident_preview(&self, key: &CatalogPreview) -> Option<Arc<Thumbnail>> {
        self.inner().previews.try_lock().ok()?.get(key)
    }

    /// Resolve a viewport's observations using the existing product store.
    /// Keep target binding, PCM access, and scheduling out of this path.
    pub fn catalog_previews(
        &self,
        keys: &[CatalogPreview],
        alive: &dyn Fn() -> bool,
    ) -> Result<(Vec<Option<Arc<Thumbnail>>>, PreviewReads)> {
        ensure!(
            keys.len() <= PREVIEW_WINDOW,
            "Preview window exceeds its limit"
        );
        let mut stats = PreviewReads::default();
        let inner = self.inner();
        let mut results = Vec::with_capacity(keys.len());
        let mut misses = Vec::new();
        {
            let mut cache = inner.previews.lock().unwrap();
            for key in keys {
                let result = cache.touch(key);
                if result.is_some() {
                    stats.resident_hits += 1;
                } else {
                    misses.push((results.len(), key));
                }
                results.push(result);
            }
            cache.measure(&mut stats);
        }
        if misses.is_empty() {
            return Ok((results, stats));
        }
        // Serialize store misses across consumers. Check residency again
        // after acquiring the database so two windows never read the same BLOB.
        let db = inner.db();
        let output = Output::SpectralPreview;
        let mut manifests = CatalogManifests::new(&db)?;
        let mut job = db.prepare_cached("SELECT id FROM jobs WHERE key=? AND obsolete=0")?;
        for (index, key) in misses {
            ensure!(alive(), "Presentation demand withdrawn");
            if let Some(preview) = inner.previews.lock().unwrap().touch(key) {
                stats.resident_hits += 1;
                results[index] = Some(preview);
                continue;
            }
            let Some(spec) = manifests.resolve(key)? else {
                continue;
            };
            let recipe = store::recipe_key(&spec, output)?;
            {
                let mut cache = inner.previews.lock().unwrap();
                if let Some(preview) = cache.by_recipe(&recipe) {
                    cache.insert(key, recipe, preview.clone());
                    stats.resident_hits += 1;
                    results[index] = Some(preview);
                    continue;
                }
            }
            let Some(id) = job.query_row([recipe], |r| r.get(0)).optional()? else {
                continue;
            };
            let data = match store::payload(&db, id, output) {
                Ok(Some(data)) => data,
                Ok(None) => continue,
                Err(error) => {
                    inner.notify();
                    eprintln!("Read compact analysis product: {error:#}");
                    continue;
                }
            };
            stats.products += 1;
            stats.bytes += data.len() as u64;
            let preview = match spectral::preview(&spec, &data) {
                Ok(preview) => Arc::new(preview),
                Err(error) => {
                    store::discard_payload(&db, id, output)?;
                    inner.notify();
                    eprintln!("Decode compact analysis product: {error:#}");
                    continue;
                }
            };
            inner
                .previews
                .lock()
                .unwrap()
                .insert(key, recipe, preview.clone());
            results[index] = Some(preview);
        }
        inner.previews.lock().unwrap().measure(&mut stats);
        Ok((results, stats))
    }

    /// Read a verified target for presentation and share it with its matching catalog revision.
    pub fn verified_preview(
        &self,
        target: &Target,
        known: Option<&CatalogPreview>,
    ) -> Result<Option<Arc<Thumbnail>>> {
        let spec = &target.spec;
        let known = known.filter(|key| {
            target.default_stream
                && spec.stream.scheme == key.scheme
                && spec.stream.audio == key.audio
                && spec
                    .stream
                    .span(key.span)
                    .is_ok_and(|bound| bound.first == spec.first && bound.end == spec.end)
        });
        if let Some(key) = known
            && let Some(preview) = self.resident_preview(key)
        {
            return Ok(Some(preview));
        }
        let preview = self.preview(target)?.map(Arc::new);
        if let (Some(key), Some(preview)) = (known, &preview) {
            self.inner().previews.lock().unwrap().insert(
                key,
                store::recipe_key(spec, Output::SpectralPreview)?,
                preview.clone(),
            );
        }
        Ok(preview)
    }
}
