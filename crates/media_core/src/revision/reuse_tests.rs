use super::*;
use sha2::{Digest, Sha256};
use std::{
    cell::Cell,
    fs,
    io::{Read, SeekFrom, Write},
};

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
#[ignore = "qualification probe requires a local NTFS temp directory that grants read-handle oplocks"]
fn windows_verification_reuse_and_disjoint_rewrites() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("audio");
    let mut bytes = vec![47; 1 << 20];
    fs::write(&path, &bytes)?;
    let stamp = path.metadata()?.modified()?;
    let unrelated = File::open(&path)?;
    let first = probe("cold", &path, &bytes, false)?;
    drop(probe("overlap", &path, &bytes, true)?);
    drop(first);
    drop(probe("disjoint", &path, &bytes, true)?);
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
    drop(probe("named stream", &alternate, &other, false)?);
    drop(probe("named stream reopen", &alternate, &other, false)?);
    // Pressure the bounded cache. Eviction must cancel a still-pending FSCTL
    // and release its handle even when there was no conflicting external open.
    for index in 0..super::verification_cache::CAPACITY {
        let other_path = dir.path().join(index.to_string());
        fs::write(&other_path, b"other")?;
        drop(VerifiedSource::open(&other_path)?);
    }
    drop(probe("after capacity eviction", &path, &bytes, false)?);
    dir.close()
}

#[test]
fn refused_read_cache_grant_requires_full_verification() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("locked");
    let bytes = vec![47; 1 << 20];
    fs::write(&path, &bytes)?;
    let owner = File::open(&path)?;
    // A shared byte-range lock permits independent reads and prevents the
    // filesystem from granting a read-handle oplock on this stream.
    owner.lock_shared()?;
    drop(probe("refused grant", &path, &bytes, false)?);
    drop(probe("refused grant reopen", &path, &bytes, false)?);
    Ok(())
}
