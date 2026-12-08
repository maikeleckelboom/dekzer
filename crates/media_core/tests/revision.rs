use media_core::{AudioRevision, VerifiedSource};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{self, Read, Write},
};

#[test]
fn mp3_picture_edits_preserve_verified_audio_but_timeline_tags_and_frame_edits_change_it()
-> io::Result<()> {
    let original = include_bytes!("fixtures/lowrate.mp3");
    let tag_len = original[6..10]
        .iter()
        .fold(0usize, |n, &b| (n << 7) + b as usize);
    let frames = &original[10 + tag_len..];
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("music.mp3");
    let measure = |bytes: &[u8]| -> io::Result<_> {
        fs::write(&path, bytes)?;
        let pin = VerifiedSource::open(&path)?;
        assert_eq!(&pin.revision().as_bytes()[..], &Sha256::digest(bytes)[..]);
        let mut reader = pin.media_source()?.select(None)?;
        let length = reader.require_length()?;
        let mut pcm = Vec::new();
        while let Some(block) = reader.next_block()? {
            pcm.extend_from_slice(block.samples);
        }
        Ok((pin.audio_revision(), (length, pcm)))
    };
    let (audio, pcm) = measure(frames)?;
    assert!(matches!(audio, AudioRevision::Mp3AudioV1(_)));
    let mut tag = b"ID3\x03\0\0\0\0\0\x19APIC\0\0\0\x0f\0\0\0image/png\0\x03\0xx".to_vec();
    tag.extend(frames);
    tag.extend(b"TAG");
    tag.extend([0; 125]);
    assert_eq!((audio, pcm), measure(&tag)?);
    tag[10..14].copy_from_slice(b"TXXX");
    assert_ne!(audio, measure(&tag)?.0);
    let mut changed = frames.to_vec();
    *changed.last_mut().unwrap() ^= 1;
    fs::write(&path, changed)?;
    assert_ne!(VerifiedSource::open(&path)?.audio_revision(), audio);
    tag.pop();
    fs::write(&path, tag)?;
    let pin = VerifiedSource::open(&path)?;
    assert_eq!(
        pin.audio_revision(),
        AudioRevision::Container(pin.revision())
    );
    Ok(())
}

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
fn attach_block(mut flac: Vec<u8>, kind: u8, body: Vec<u8>) -> Vec<u8> {
    let mut pos = 4;
    loop {
        let last = flac[pos] & 128 != 0;
        flac[pos] &= 127;
        pos += 4 + u32::from_be_bytes([0, flac[pos + 1], flac[pos + 2], flac[pos + 3]]) as usize;
        if last {
            break;
        }
    }
    let mut header = (body.len() as u32).to_be_bytes();
    header[0] = 128 | kind;
    flac.splice(pos..pos, header.into_iter().chain(body));
    flac
}

fn attach_picture(flac: Vec<u8>, picture: &[u8]) -> Vec<u8> {
    let mut body = 3u32.to_be_bytes().to_vec();
    body.extend(9u32.to_be_bytes());
    body.extend(b"image/png");
    for field in [0u32, 1, 1, 24, 0, picture.len() as u32] {
        body.extend(field.to_be_bytes());
    }
    body.extend(picture);
    attach_block(flac, 6, body)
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
    let comment = |field: &[u8]| {
        let mut bytes = vec![0; 4]; // empty vendor
        bytes.extend(1u32.to_le_bytes());
        bytes.extend((field.len() as u32).to_le_bytes());
        bytes.extend(field);
        attach_block(flac.to_vec(), 4, bytes)
    };
    assert_eq!(measure(&comment(b"ARTIST=Corrected credit"))?.1, audio);
    assert_ne!(
        measure(&comment(b"WAVEFORMATEXTENSIBLE_CHANNEL_MASK=0x3"))?.1,
        audio
    );
    assert!(matches!(audio, AudioRevision::FlacAudioV2(_)));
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

#[test]
fn pcm_wave_skips_descriptive_tags_but_keeps_format_and_every_sample() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("music.wav");
    let make = |number: u8, value: u8, tag: &[u8; 4]| {
        let mut bytes =
            b"RIFF\0\0\0\0WAVEfmt \x10\0\0\0\x01\0\x01\0\x80\xbb\0\0\0\x77\x01\0\x02\0\x10\0"
                .to_vec();
        bytes.extend(b"LIST\x0e\0\0\0");
        bytes.extend(tag);
        bytes.extend(b"INAM\x02\0\0\0");
        bytes.extend([number, 0]);
        bytes.extend(b"data\x04\0\0\0");
        bytes.extend([value, 0, 2, 0]);
        let size = (bytes.len() - 8) as u32;
        bytes[4..8].copy_from_slice(&size.to_le_bytes());
        bytes
    };
    let read = |bytes| -> io::Result<_> {
        fs::write(&path, bytes)?;
        let source = VerifiedSource::open(&path)?;
        Ok((source.revision(), source.audio_revision()))
    };
    let a = read(make(65, 1, b"INFO"))?;
    assert!(matches!(a.1, AudioRevision::PcmWaveV1(_)));
    let b = read(make(66, 1, b"INFO"))?;
    assert_ne!(a.0, b.0);
    assert_eq!(a.1, b.1);
    assert_ne!(a.1, read(make(66, 2, b"INFO"))?.1);
    let unknown = read(make(66, 1, b"wavl"))?;
    assert_eq!(unknown.1, AudioRevision::Container(unknown.0));
    Ok(())
}

/// Revision schemes are never redefined: persisted digests name them. These
/// digests were recorded from the fixtures and must not change with a
/// hashing, decoding or tag-parsing dependency.
#[test]
fn revision_schemes_keep_their_recorded_digests() -> io::Result<()> {
    let fixtures = std::path::PathBuf::from(
        std::env::var_os("CARGO_MANIFEST_DIR").expect("run by cargo test"),
    )
    .join("tests/fixtures");
    let hex = |bytes: &[u8; 32]| bytes.iter().map(|b| format!("{b:02x}")).collect::<String>();
    let mut recorded = Vec::new();
    for name in ["impulses.flac", "lowrate.mp3", "edit.m4a", "linear.w64"] {
        let pin = VerifiedSource::open(&fixtures.join(name))?;
        let audio = pin.audio_revision();
        recorded.push(format!(
            "{name} {} {} {}",
            hex(pin.revision().as_bytes()),
            audio.scheme(),
            hex(audio.as_bytes())
        ));
    }
    assert_eq!(recorded, GOLDEN);
    Ok(())
}

const GOLDEN: [&str; 4] = [
    "impulses.flac a3435f65fad3a151b2cdc2e8801322b82e9b9ff1a3b8fb702100a0c1981d121a flac-audio-sha256-v2 d75344ff9282d6bd72f737efd1d3aa8a4b484f3c8b540a2b483d51b5625f1fc3",
    "lowrate.mp3 001166640602f73447c9515471db48042d9e4dd96e9a34838ce6995a205f1147 mp3-audio-sha256-v1 76db09b5b2f4e6390f9e2365abc9e228a57690d51aefd3c682607a5ba3238fe7",
    "edit.m4a c71c6c4024335892849996f4e1c6762ad8e286e213a7ff2a8c900eb63545fd03 container-sha256-v1 c71c6c4024335892849996f4e1c6762ad8e286e213a7ff2a8c900eb63545fd03",
    "linear.w64 fb42866f695ad36b0e4b573a6a6a369b1a189ecdc5e0bbff7cb390bcba915491 container-sha256-v1 fb42866f695ad36b0e4b573a6a6a369b1a189ecdc5e0bbff7cb390bcba915491",
];
