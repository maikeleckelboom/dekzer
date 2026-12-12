use super::*;
use sha2::{Digest, Sha256};
use std::{
    cell::Cell,
    fs,
    io::{Read, SeekFrom, Write},
};

// The pressure fixture would evict entries being measured by the NTFS probe.
static PROBE: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[derive(Clone, Copy, Default)]
struct Metrics {
    hits: u64,
    bytes: u64,
}

thread_local! { static METRICS: Cell<Metrics> = const { Cell::new(Metrics { hits: 0, bytes: 0 }) }; }

pub(super) fn hit() {
    METRICS.set(Metrics {
        hits: METRICS.get().hits + 1,
        ..METRICS.get()
    });
}

pub(super) struct CountingReader<'a>(pub &'a File);
impl Read for CountingReader<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.0.read(buf)?;
        METRICS.set(Metrics {
            bytes: METRICS.get().bytes + n as u64,
            ..METRICS.get()
        });
        Ok(n)
    }
}

fn probe(label: &str, path: &Path, expected: &[u8], hit: bool) -> io::Result<VerifiedSource> {
    METRICS.set(Metrics::default());
    let source = VerifiedSource::open(path)?;
    source.revalidate()?;
    let actual = METRICS.get();
    eprintln!(
        "{label} verification_hits={} digest_bytes_read={}",
        actual.hits, actual.bytes
    );
    assert_eq!(
        source.revision().as_bytes()[..],
        Sha256::digest(expected)[..],
        "{label}"
    );
    assert_eq!(actual.hits, u64::from(hit), "{label}");
    assert_eq!(
        actual.bytes,
        if hit { 0 } else { expected.len() as u64 },
        "{label}"
    );
    Ok(source)
}

#[test]
#[ignore = "qualification probe requires a local NTFS temp directory with file IDs and named streams"]
fn windows_verification_reuse_and_disjoint_rewrites() -> io::Result<()> {
    let _probe = PROBE.lock().unwrap();
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("audio");
    let mut bytes = vec![47; 1 << 20];
    fs::write(&path, &bytes)?;
    let stamp = path.metadata()?.modified()?;
    let unrelated = File::open(&path)?;
    let first = probe("cold", &path, &bytes, false)?;
    let second = std::thread::scope(|s| {
        s.spawn(|| probe("overlap on another thread", &path, &bytes, true))
            .join()
            .unwrap()
    })?;
    drop(first);
    // The overlapping lease still owns the original pin and digest.
    drop(probe("handoff", &path, &bytes, true)?);
    assert!(OpenOptions::new().write(true).open(&path).is_err());
    drop(second);
    drop(probe("disjoint", &path, &bytes, false)?);
    for (label, offset) in [("rewrite one", 499_999), ("rewrite two", 500_000)] {
        let mut writer = OpenOptions::new().write(true).open(&path)?;
        bytes[offset] ^= 1;
        writer.seek(SeekFrom::Start(offset as u64))?;
        writer.write_all(&bytes[offset..=offset])?;
        writer.set_modified(stamp)?;
        drop(writer);
        assert_eq!(path.metadata()?.modified()?, stamp);
        let pin = probe(label, &path, &bytes, false)?;
        assert!(OpenOptions::new().write(true).open(&path).is_err());
        assert_eq!(pin.reader()?.stream_position()?, 0);
    }
    drop(unrelated);

    let replacement = dir.path().join("replacement");
    bytes[499_999] ^= 1;
    fs::write(&replacement, &bytes)?;
    OpenOptions::new()
        .write(true)
        .open(&replacement)?
        .set_modified(stamp)?;
    fs::rename(&replacement, &path)?;
    drop(probe("replacement", &path, &bytes, false)?);

    // Streams share the base file's native object ID. Qualify the explicit
    // fallback on a real named stream and ensure repeated opens hash it.
    let alternate = dir.path().join("audio:evidence");
    let other = vec![83; bytes.len()];
    fs::write(&alternate, &other)?;
    let mut named = probe("named stream", &alternate, &other, false)?;
    drop(probe("named stream overlap", &alternate, &other, false)?);
    // Redirect the locator to a different stream of the same base object.
    // Publication and readers must still validate the bytes they reopen.
    let twin = dir.path().join("audio:twin");
    fs::write(&twin, &other)?;
    named.lease.path = twin;
    assert!(named.revalidate().is_err());
    assert!(named.reader().is_err());
    drop(named);
    // Evict the lookup for a still-live owner; its original pin stays valid.
    let original = probe("before pressure", &path, &bytes, false)?;
    let mut owners = Vec::new();
    for index in 0..super::verification_cache::CAPACITY {
        let other_path = dir.path().join(index.to_string());
        fs::write(&other_path, b"other")?;
        owners.push(VerifiedSource::open(&other_path)?);
    }
    drop(probe("after capacity eviction", &path, &bytes, false)?);
    original.revalidate()?;
    drop(original);
    drop(owners);
    dir.close()
}

#[test]
fn unrelated_verification_and_renames_finish_under_cache_pressure() -> io::Result<()> {
    use std::{
        collections::VecDeque,
        sync::{Barrier, mpsc},
        thread,
        time::Duration,
    };

    const COUNT: usize = super::verification_cache::CAPACITY * 3;
    let _probe = PROBE.lock().unwrap();
    let dir = tempfile::tempdir()?;
    let mut from = dir.path().join("original");
    let mut to = dir.path().join("renamed");
    fs::write(&from, b"movable")?;
    let mut paths = Vec::new();
    for i in 0..COUNT {
        let path = dir.path().join(i.to_string());
        fs::write(&path, b"independent")?;
        paths.push(path);
    }

    // Both operations must finish even if the other stream has just lost
    // its last lease. Let the workers own the fixture through cleanup.
    let (done, completion) = mpsc::channel();
    thread::spawn(move || {
        let start = Barrier::new(2);
        let result = thread::scope(|scope| -> io::Result<()> {
            let verifier = scope.spawn(|| -> io::Result<()> {
                start.wait();
                let mut owners = VecDeque::new();
                for path in paths {
                    let owner = VerifiedSource::open(&path)?;
                    assert_eq!(
                        owner.revision().as_bytes()[..],
                        Sha256::digest(b"independent")[..]
                    );
                    owners.push_back(owner);
                    if owners.len() > super::verification_cache::CAPACITY {
                        owners.pop_front();
                    }
                }
                Ok(())
            });
            start.wait();
            for _ in 0..COUNT {
                drop(VerifiedSource::open(&from)?);
                fs::rename(&from, &to)?;
                std::mem::swap(&mut from, &mut to);
            }
            verifier.join().unwrap()
        });
        let _ = done.send(result.and_then(|()| dir.close()));
    });
    completion
        .recv_timeout(Duration::from_secs(10))
        .expect("Verification and rename must both finish")
}

#[test]
fn transient_audio_never_substitutes_for_a_verified_container() -> io::Result<()> {
    let _probe = PROBE.lock().unwrap();
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("audio.wav");
    let mut wav = b"RIFF\x28\0\0\0WAVEfmt \x10\0\0\0\x01\0\x02\0\x80\xbb\0\0\0\xee\x02\0\x04\0\x10\0data\x04\0\0\0\x01\0\x02\0".to_vec();
    fs::write(&path, &wav)?;
    let audio = VerifiedAudio::open_while(&path, &|| true)?;
    assert!(matches!(
        audio.audio_revision(),
        AudioRevision::PcmWaveV1(_)
    ));
    let digest = ContainerRevision(Sha256::digest(&wav).into());
    let fallback = verification_cache::verify(open_source(&path)?, false, true, &|| true)?;
    assert_eq!(fallback.revision, Some(digest));
    assert_eq!(fallback.audio, audio.audio_revision());
    drop(fallback);
    assert!(OpenOptions::new().write(true).open(&path).is_err());
    let full = VerifiedSource::open(&path)?;
    assert_eq!(full.revision(), digest);
    assert_eq!(audio.audio_revision(), full.audio_revision());
    let again = VerifiedAudio::open_while(&path, &|| true)?;
    if audio.pin.stream.is_some() {
        // This fixture is an unnamed stream.
        assert!(audio.pin.revision.is_none());
        assert!(std::sync::Arc::ptr_eq(&again.pin, &full.lease.pin));
    } else {
        assert_eq!(audio.pin.revision, Some(digest));
    }
    assert!(VerifiedAudio::open_while(&path, &|| false).is_err());
    drop((again, audio, full));

    // An unrecognized trailer must include the earlier data in the raw key.
    wav.extend_from_slice(b"XXXX\0\0\0\0");
    wav[4] += 8;
    fs::write(&path, &wav)?;
    let fallback = VerifiedAudio::open_while(&path, &|| true)?;
    assert_eq!(
        fallback.audio_revision(),
        AudioRevision::Container(ContainerRevision(Sha256::digest(&wav).into()))
    );
    drop(fallback);
    dir.close()
}

#[test]
fn audio_and_full_digests_agree_at_format_boundaries() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("probe");
    let compare = |bytes: &[u8], skip: bool| -> io::Result<()> {
        fs::write(&path, bytes)?;
        let (raw, expected) = digest::revisions(&File::open(&path)?, false, &|| true)?;
        assert_eq!(raw, Some(ContainerRevision(Sha256::digest(bytes).into())));
        let (container, actual) = digest::revisions(&File::open(&path)?, true, &|| true)?;
        assert_eq!(actual, expected);
        assert_eq!(container, if skip { None } else { raw });
        Ok(())
    };
    let mut bytes = b"fLaC\x80\0\0\x22".to_vec();
    bytes.extend([0; 34]);
    bytes.extend([255, 248]);
    bytes.resize(400_000, 42);
    compare(&bytes, true)?;
    let calls = Cell::new(0);
    assert!(
        digest::revisions(&File::open(&path)?, true, &|| {
            calls.set(calls.get() + 1);
            calls.get() < 3
        })
        .is_err()
    );
    bytes[43] = 0;
    compare(&bytes, false)?;

    for chunks in [127, 128] {
        let mut wav = b"RIFF\0\0\0\0WAVEfmt \x10\0\0\0\x01\0".to_vec();
        wav.extend([0; 14]);
        for _ in 2..chunks {
            wav.extend_from_slice(b"JUNK\0\0\0\0");
        }
        wav.extend_from_slice(b"data\x03\0\0\0abc\0");
        let length = wav.len() as u32 - 8;
        wav[4..8].copy_from_slice(&length.to_le_bytes());
        compare(&wav, chunks < 128)?;
    }
    dir.close()
}
