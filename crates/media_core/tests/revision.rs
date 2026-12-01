use media_core::{AudioRevision, VerifiedSource};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{self, Read, Write},
};

#[test]
fn container_revision_reads_the_middle_and_resists_competing_writers() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("record");
    let mut bytes = vec![47; 1 << 20];
    fs::write(&path, &bytes)?;
    let stamp = fs::metadata(&path)?.modified()?;
    let unrelated_reader = fs::File::open(&path)?;
    let source = VerifiedSource::open(&path)?;
    let initial = source.revision();
    assert_eq!(&initial.as_bytes()[..], &Sha256::digest(&bytes)[..]);
    let mut a = source.reader()?;
    a.read_exact(&mut [0; 31])?;
    assert_eq!(std::io::Seek::stream_position(&mut source.reader()?)?, 0);
    #[cfg(windows)]
    {
        assert!(fs::OpenOptions::new().write(true).open(&path).is_err());
        assert!(fs::rename(&path, dir.path().join("replacement")).is_err());
    }
    drop(a);
    drop(source);
    bytes[499_999] ^= 1;
    let mut writer = fs::File::create(&path)?;
    writer.write_all(&bytes)?;
    writer.set_modified(stamp)?;
    #[cfg(windows)]
    assert!(VerifiedSource::open(&path).is_err());
    drop(writer);
    let replaced = VerifiedSource::open(&path)?;
    assert_ne!(replaced.revision(), initial);
    assert_eq!(
        &replaced.revision().as_bytes()[..],
        &Sha256::digest(&bytes)[..]
    );
    drop(unrelated_reader);
    assert!(VerifiedSource::open_while(&path, &|| false).is_err());
    Ok(())
}

// Small synthetic FLAC from the legacy deterministic stem fixture. Append
// a standard picture block while retaining all existing metadata and frames.
fn attach_picture(mut flac: Vec<u8>, picture: &[u8]) -> Vec<u8> {
    let mut pos = 4;
    loop {
        let last = flac[pos] & 128 != 0;
        flac[pos] &= 127;
        pos += 4 + u32::from_be_bytes([0, flac[pos + 1], flac[pos + 2], flac[pos + 3]]) as usize;
        if last {
            break;
        }
    }
    let mut body = 3u32.to_be_bytes().to_vec();
    body.extend(9u32.to_be_bytes());
    body.extend(b"image/png");
    for field in [0u32, 1, 1, 24, 0, picture.len() as u32] {
        body.extend(field.to_be_bytes());
    }
    body.extend(picture);
    let mut header = (body.len() as u32).to_be_bytes();
    header[0] = 128 | 6;
    flac.splice(pos..pos, header.into_iter().chain(body));
    flac
}

#[test]
fn picture_edits_preserve_flac_audio_and_its_decoded_timeline() -> io::Result<()> {
    let flac = include_bytes!("fixtures/impulses.flac");
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("music.flac");
    let measure = |bytes: &[u8]| -> io::Result<_> {
        fs::write(&path, bytes)?;
        let verified = VerifiedSource::open(&path)?;
        let mut reader = verified.media_source()?.select(None)?;
        let length = reader.require_length()?;
        let mut pcm = Vec::new();
        while let Some(block) = reader.next_block()? {
            pcm.extend_from_slice(block.samples);
        }
        Ok((
            verified.revision(),
            verified.audio_revision(),
            (reader.sample_rate(), length, pcm),
        ))
    };
    let (container, audio, pcm) = measure(flac)?;
    assert!(matches!(audio, AudioRevision::FlacAudioV1(_)));
    let edited = attach_picture(flac.to_vec(), b"picture payload");
    let (changed, equivalent, decoded) = measure(&edited)?;
    assert_ne!(container, changed);
    assert_eq!((audio, pcm), (equivalent, decoded));
    let mut changed_audio = edited;
    *changed_audio.last_mut().unwrap() ^= 1;
    fs::write(&path, changed_audio)?;
    assert_ne!(VerifiedSource::open(&path)?.audio_revision(), audio);
    fs::write(&path, b"fLaC\x80\x00\x01\x00truncated")?;
    let malformed = VerifiedSource::open(&path)?;
    assert_eq!(
        malformed.audio_revision(),
        AudioRevision::Container(malformed.revision())
    );
    Ok(())
}

#[cfg(unix)]
#[test]
fn in_place_writes_and_replacements_leave_verified_cursor_on_snapshot() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("source");
    fs::write(&path, b"original")?;
    let source = VerifiedSource::open(&path)?;
    fs::write(&path, b"modified")?;
    assert!(source.revalidate().is_err());
    fs::rename(&path, dir.path().join("old"))?;
    fs::write(&path, b"original")?;
    assert!(source.revalidate().is_err());
    let mut bytes = Vec::new();
    source.reader()?.read_to_end(&mut bytes)?;
    assert_eq!(bytes, b"original");
    Ok(())
}
