//! Worker-owned gallery rasters. Each visible image slot owns one ImageView.
//! Pan and zoom crop the returned pixels. Request another size only when the
//! required resolution class changes.
use super::{DECODERS, gallery::Gallery};
use anyhow::{Context, Result, bail, ensure};
use artwork_image::{Rendition, Size};
use async_channel::{Receiver, Sender};
use hashlink::LinkedHashMap;
use library_core::store::VerifiedImage;
use std::{
    collections::VecDeque,
    ffi::OsString,
    path::PathBuf,
    sync::{
        Arc, Condvar, Mutex, Weak,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
};

const CACHE_BYTES: usize = 96 << 20;
const CACHE_ENTRIES: usize = 64;
const PENDING: usize = 16;

#[derive(Default)]
pub(crate) struct ImageView {
    generation: Arc<AtomicU64>,
}
impl ImageView {
    /// Invalidate before changing release, asset, or resolution.
    pub fn cancel(&self) {
        self.generation.fetch_add(1, Ordering::AcqRel);
    }
}
impl Drop for ImageView {
    fn drop(&mut self) {
        self.cancel();
    }
}

struct Job {
    gallery: Arc<Gallery>,
    path: PathBuf,
    size: Size,
    generation: Arc<AtomicU64>,
    expected: u64,
    reply: Sender<Result<Decoded>>,
}
impl Job {
    fn current(&self) -> bool {
        !self.reply.is_closed() && self.generation.load(Ordering::Acquire) == self.expected
    }
}

pub(crate) struct ImageTicket {
    queue: Arc<Queue>,
    gallery: Arc<Gallery>,
    path: PathBuf,
    generation: Arc<AtomicU64>,
    expected: u64,
    reply: Receiver<Result<Decoded>>,
}
/// An unread ticket has no ownership of raster memory or open media.
struct Decoded {
    pixels: Weak<Rendition>,
    digest: [u8; 32],
}

/// Keep the verified source open across the worker-to-view handoff. Consume
/// this short-lived receipt in the foreground update that installs the image.
pub(crate) struct ImageReceipt {
    pixels: Arc<Rendition>,
    _source: VerifiedImage,
    ticket: ImageTicket,
}
impl ImageReceipt {
    /// The pixels about to be published, for display preparation on the
    /// worker while the verified source stays open.
    pub fn rendition(&self) -> &Rendition {
        &self.pixels
    }
    pub fn publish(self) -> Result<Arc<Rendition>> {
        ensure!(self.ticket.current(), "Artwork request superseded");
        Ok(self.pixels)
    }
}
impl ImageTicket {
    /// Wait for the worker without claiming the pixels. A neighbor asked for
    /// ahead of time stays in the cache for the reader to claim.
    pub async fn settle(self) {
        let _ = self.reply.recv().await;
    }
    fn current(&self) -> bool {
        !self.queue.closed.load(Ordering::Acquire)
            && self.generation.load(Ordering::Acquire) == self.expected
    }
    /// Run on the background executor. The owner or the bytes may have
    /// changed while this ticket was waiting for its consumer.
    pub async fn receive_on_worker(self) -> Result<ImageReceipt> {
        let decoded = self
            .reply
            .recv()
            .await
            .context("Artwork request canceled")??;
        let _permit = DECODERS.acquire().await;
        ensure!(self.current(), "Artwork request superseded");
        let pixels = decoded
            .pixels
            .upgrade()
            .context("Gallery image evicted before display. Request it again.")?;
        let source = self
            .gallery
            .verified_asset(&self.path, &|| self.current())?;
        ensure!(
            *source.digest() == decoded.digest,
            "Artwork changed before display"
        );
        source.revalidate_while(&|| self.current())?;
        self.gallery.check_current()?;
        Ok(ImageReceipt {
            pixels,
            _source: source,
            ticket: self,
        })
    }
}

#[derive(Default)]
struct Queue {
    pending: Mutex<VecDeque<Job>>,
    changed: Condvar,
    closed: AtomicBool,
}

/// The profile's one delivery service, started with the first reader that
/// asks for it and released with the application.
#[derive(Default)]
struct Shared(Option<Arc<ImageDelivery>>);
impl gpui_kit::Global for Shared {}

pub(crate) fn shared(cx: &mut gpui_kit::App) -> Result<Arc<ImageDelivery>> {
    if let Some(service) = &cx.default_global::<Shared>().0 {
        return Ok(service.clone());
    }
    let service = Arc::new(ImageDelivery::new()?);
    cx.default_global::<Shared>().0 = Some(service.clone());
    Ok(service)
}

/// Share one service per open profile. Its single gallery worker uses one of
/// the player's two original-image decode permits. Dropping the service
/// cancels pending and running jobs and releases the raster cache.
pub(crate) struct ImageDelivery {
    queue: Arc<Queue>,
}
impl ImageDelivery {
    pub fn new() -> Result<Self> {
        let queue = Arc::new(Queue::default());
        let worker = queue.clone();
        std::thread::Builder::new()
            .name("gallery-images".into())
            .spawn(move || run(&worker))?;
        Ok(Self { queue })
    }
    pub fn request(
        &self,
        view: &ImageView,
        gallery: Arc<Gallery>,
        path: PathBuf,
        size: Size,
    ) -> Result<ImageTicket> {
        let (reply, receiver) = async_channel::bounded(1);
        let mut jobs = self.queue.pending.lock().unwrap();
        let expected = view
            .generation
            .fetch_add(1, Ordering::AcqRel)
            .wrapping_add(1);
        jobs.retain(Job::current);
        ensure!(jobs.len() < PENDING, "Gallery image queue is full");
        jobs.push_back(Job {
            gallery: gallery.clone(),
            path: path.clone(),
            size,
            generation: view.generation.clone(),
            expected,
            reply,
        });
        self.queue.changed.notify_one();
        Ok(ImageTicket {
            queue: self.queue.clone(),
            gallery,
            path,
            generation: view.generation.clone(),
            expected,
            reply: receiver,
        })
    }
}
impl Drop for ImageDelivery {
    fn drop(&mut self) {
        let mut jobs = self.queue.pending.lock().unwrap();
        self.queue.closed.store(true, Ordering::Release);
        jobs.clear();
        self.queue.changed.notify_one();
    }
}

fn run(queue: &Queue) {
    let mut cache = Cache::default();
    loop {
        let job = {
            let jobs = queue.pending.lock().unwrap();
            let mut jobs = queue
                .changed
                .wait_while(jobs, |jobs| {
                    jobs.is_empty() && !queue.closed.load(Ordering::Acquire)
                })
                .unwrap();
            let Some(job) = jobs.pop_front() else { return };
            job
        };
        let active = || !queue.closed.load(Ordering::Acquire) && job.current();
        if active() {
            let result = cache.load(&job, &active);
            if active() {
                let _ = job.reply.try_send(result);
            }
        }
    }
}

#[derive(Default)]
struct Cache {
    entries: LinkedHashMap<([u8; 32], Size), Arc<Rendition>>,
    bytes: usize,
}
impl Cache {
    fn load(&mut self, job: &Job, active: &dyn Fn() -> bool) -> Result<Decoded> {
        let source = job.gallery.verified_asset(&job.path, active)?;
        let key = (*source.digest(), job.size);
        let pixels = if let Some(hit) = self.entries.to_back(&key) {
            hit.clone()
        } else {
            let _permit = DECODERS.acquire_blocking();
            ensure!(active(), "Artwork request superseded");
            let (file, offset, length) = source.range()?;
            let result = artwork_image::rendition(file, offset, length, job.size, active)
                .context("Image could not be decoded within the JPEG/PNG rendition limits")?;
            Arc::new(result)
        };
        source.revalidate_while(active)?;
        job.gallery.check_current()?;
        ensure!(active(), "Artwork request superseded");
        if !self.entries.contains_key(&key) {
            let bytes = pixels.pixels.as_bytes().len();
            if bytes <= CACHE_BYTES {
                while self.bytes + bytes > CACHE_BYTES || self.entries.len() >= CACHE_ENTRIES {
                    let (_, old) = self.entries.pop_front().unwrap();
                    self.bytes -= old.pixels.as_bytes().len();
                }
                self.bytes += bytes;
                self.entries.insert(key, pixels.clone());
            }
        }
        Ok(Decoded {
            digest: key.0,
            pixels: Arc::downgrade(&pixels),
        })
    }
}

/// Headless reader for the same verified pixels that a gallery view receives.
pub(crate) fn inspect(args: impl IntoIterator<Item = OsString>) -> Result<serde_json::Value> {
    use library_core::store::artwork_edits::OwnerKind;
    let mut args = args.into_iter();
    let db = PathBuf::from(args.next().context("Expected a catalog database")?);
    let member = super::inspection::disc_id(args.next())?;
    let kind = match args.next().as_deref().and_then(|v| v.to_str()) {
        Some("release") => OwnerKind::Release,
        Some("disc") => OwnerKind::Disc,
        _ => bail!("Expected release or disc"),
    };
    let path = PathBuf::from(args.next().context("Expected an inventory location")?);
    let size = match args.next().as_deref().and_then(|v| v.to_str()) {
        Some("thumbnail") => Size::Thumbnail,
        Some("preview") => Size::Preview,
        Some("fullscreen") => Size::Fullscreen,
        Some("original") => Size::Original,
        _ => bail!("Expected thumbnail, preview, fullscreen or original"),
    };
    ensure!(args.next().is_none(), "Unexpected rendition argument");
    let mut gallery = Gallery::open(&db, member, kind, &|| true)?;
    if let Some(locator) = library_core::store::PictureLocator::parse(&path)? {
        gallery = gallery.with_pictures(locator.file, &|| true)?;
    }
    let delivery = ImageDelivery::new()?;
    let view = ImageView::default();
    let ticket = delivery.request(&view, Arc::new(gallery), path, size)?;
    let result = gpui_kit::block_on(ticket.receive_on_worker())?.publish()?;
    Ok(serde_json::json!({
        "original_dimensions": result.original_dimensions,
        "width": result.pixels.width(), "height": result.pixels.height(),
        "raster_bytes": result.pixels.as_bytes().len()
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use library_core::store::{Store, index_root, musical_owners::OwnerKind};
    use std::{fs, path::Path};

    fn catalog(db: &Path, folder: &Path) -> Result<Arc<Gallery>> {
        let mut store = Store::open(db)?;
        let root = store.add_root(folder)?;
        index_root(&mut store, root, None, &|| true, &mut |_| {})?;
        let album = store.albums(Some(root), "")?.remove(0).id;
        Ok(Arc::new(Gallery::open(
            db,
            album,
            OwnerKind::Release,
            &|| true,
        )?))
    }

    #[test]
    fn cache_reuses_verified_pixels_and_fences_replacements_and_canceled_views() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let folder = temp.path().join("Album");
        fs::create_dir(&folder)?;
        media_core::fixtures::stereo_wav(&folder.join("disc.wav"), 32000, 64000);
        fs::write(
            folder.join("disc.cue"),
            "TITLE \"Disc\"\nFILE \"disc.wav\" WAVE\nTRACK 01 AUDIO\n INDEX 01 00:00:00\n",
        )?;
        let file = folder.join("front.png");
        let save =
            |value| image::RgbImage::from_pixel(600, 400, image::Rgb([value; 3])).save(&file);
        save(17)?;
        let gallery = catalog(&temp.path().join(library_core::schema::FILE_NAME), &folder)?;
        let service = ImageDelivery::new()?;
        let view = ImageView::default();
        let request =
            || service.request(&view, gallery.clone(), "front.png".into(), Size::Original);
        let original = gpui_kit::block_on(request()?.receive_on_worker())?.publish()?;
        let revisit = gpui_kit::block_on(request()?.receive_on_worker())?.publish()?;
        assert!(Arc::ptr_eq(&original, &revisit));
        let pending = request()?;
        view.cancel();
        assert!(gpui_kit::block_on(pending.receive_on_worker()).is_err());
        // A consumer may be delayed after the worker finishes. The unread
        // response must neither pin the old file nor publish stale pixels.
        let delayed = request()?;
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while delayed.reply.is_empty() {
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        save(23)?;
        assert!(gpui_kit::block_on(delayed.receive_on_worker()).is_err());
        let after = gpui_kit::block_on(request()?.receive_on_worker())?.publish()?;
        assert!(!Arc::ptr_eq(&original, &after));
        assert_eq!(after.pixels.as_bytes()[0], 23);
        let receipt = gpui_kit::block_on(request()?.receive_on_worker())?;
        view.cancel();
        assert!(receipt.publish().is_err());
        let stale_binding = request()?;
        gallery.commit(
            &library_core::store::artwork_edits::EditRequest {
                binding: gallery.binding.clone().unwrap(),
                change: library_core::store::artwork_edits::Change::SetCover {
                    path: "front.png".into(),
                    digest: gallery.edit_digest(Path::new("front.png"), &|| true)?,
                },
            },
            &|| true,
        )?;
        assert!(gpui_kit::block_on(stale_binding.receive_on_worker()).is_err());
        Ok(())
    }

    #[test]
    #[ignore = "requires read-only DEKZER_ARTWORK_RELEASE and DEKZER_ARTWORK_LOCATION"]
    fn measure_gallery_revisit() -> Result<()> {
        use audio_core::{Command, Status, Transport};
        use std::time::{Duration, Instant};
        let folder = PathBuf::from(std::env::var_os("DEKZER_ARTWORK_RELEASE").unwrap());
        let path = PathBuf::from(std::env::var_os("DEKZER_ARTWORK_LOCATION").unwrap());
        let temp = tempfile::tempdir()?;
        let gallery = catalog(&temp.path().join(library_core::schema::FILE_NAME), &folder)?;
        let service = ImageDelivery::new()?;
        let view = ImageView::default();
        // The real Windows output session runs silently under the test build.
        // Use a generated recording so the seek has a known destination.
        let wav = temp.path().join("playing.wav");
        media_core::fixtures::stereo_wav(&wav, 32000, 32000 * 30);
        let transport = Transport::new(0., None, None);
        let tracks = [library_core::library::Track::file(wav)]
            .into_iter()
            .collect();
        transport.send(Command::Play(tracks, 0), None)?;
        let wait_for = |ready: &dyn Fn(&Status) -> bool| -> Result<Status> {
            let deadline = Instant::now() + Duration::from_secs(8);
            loop {
                let (s, _) = transport.state();
                if ready(&s) {
                    return Ok(s);
                }
                ensure!(
                    Instant::now() < deadline,
                    "Transport failed to reach the requested position"
                );
                std::thread::sleep(Duration::from_millis(2));
            }
        };
        let playing = wait_for(&|s| s.playing && s.position > 0.)?;
        let request = || service.request(&view, gallery.clone(), path.clone(), Size::Original);
        let cold = Instant::now();
        let ticket = request()?;
        while !service.queue.pending.lock().unwrap().is_empty() {
            ensure!(
                cold.elapsed() < Duration::from_secs(5),
                "Gallery worker failed to start"
            );
            std::thread::yield_now();
        }
        let seek = Instant::now();
        transport.send(Command::SeekTo(audio_core::Seconds(15.)), playing.entry)?;
        wait_for(&|s| s.playing && s.position >= 15. && s.position < 17.)?;
        let seek_elapsed = seek.elapsed();
        let overlapped = ticket.reply.is_empty();
        let first = gpui_kit::block_on(ticket.receive_on_worker())?.publish()?;
        let cold_elapsed = cold.elapsed();
        let warm = Instant::now();
        assert!(Arc::ptr_eq(
            &first,
            &gpui_kit::block_on(request()?.receive_on_worker())?.publish()?
        ));
        println!(
            "{:?}, {} raster bytes, cold {cold_elapsed:?}, verified cache hit {:?}, playing seek {seek_elapsed:?}, seek finished during gallery delivery = {overlapped}",
            first.original_dimensions,
            first.pixels.as_bytes().len(),
            warm.elapsed()
        );
        transport.sender().shutdown();
        Ok(())
    }
}
