use media_core::{AudioReader, FrameLength, MediaSource, PreparationCache};
use std::{cell::Cell, fs, io, path::PathBuf};

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").expect("run by cargo test"))
        .join("tests/fixtures")
        .join(name)
}

fn window(reader: &mut AudioReader, count: usize) -> io::Result<Vec<f32>> {
    let mut out = Vec::new();
    while out.len() < count {
        let Some(block) = reader.next_block()? else {
            break;
        };
        assert_eq!(block.layout.count(), 1);
        out.extend_from_slice(&block.samples[..(count - out.len()).min(block.frames())]);
    }
    Ok(out)
}

#[test]
fn coded_lengths_edits_and_repeated_seeks() -> io::Result<()> {
    for (name, frames, estimated, tolerance) in [
        ("edit.m4a", 38400, false, 0.025),
        ("coded.aac", 39936, true, 0.025),
        ("headerless.mp3", 40320, true, 0.00001),
        ("lowrate.mp3", 20736, true, 0.00001),
        ("granules.opus", 38400, false, 0.001),
        ("blocks.webm", 38400, false, 0.001),
        ("lossless.wv", 38400, false, 0.0),
    ] {
        let path = fixture(name);
        let mut reader = MediaSource::open(&path)?.select(None)?;
        assert_eq!(
            reader.sample_rate(),
            if name == "lowrate.mp3" { 24000 } else { 48000 }
        );
        assert_eq!(
            matches!(reader.length(), FrameLength::Estimated(_)),
            estimated,
            "{name}"
        );
        let mut counted = MediaSource::open(&path)?.select(None)?;
        assert_eq!(
            counted.require_length()?,
            frames as u64,
            "{name} cold packet count"
        );
        let reference = window(&mut reader, usize::MAX)?;
        assert_eq!(
            window(&mut counted, usize::MAX)?,
            reference,
            "{name} after count"
        );
        assert_eq!(reference.len(), frames, "{name}");
        assert!(reference.iter().any(|x| x.abs() > 0.1));
        assert_eq!(reader.require_length()?, frames as u64);
        for pos in [frames - 98, 4101, frames / 2, 0, frames - 1] {
            let count = 97.min(frames - pos);
            let expected = &reference[pos..pos + count];
            reader.seek(pos as u64)?;
            let fast = window(&mut reader, count)?;
            assert_eq!(fast.len(), count);
            let peak = fast
                .iter()
                .zip(expected)
                .map(|(a, b)| (a - b).abs())
                .fold(0., f32::max);
            assert!(peak <= tolerance, "{name} frame {pos} peak {peak}");
            let mut sequential =
                MediaSource::open(&path)?.reconstruct_while(None, pos as u64, &|| true)?;
            assert_eq!(
                window(&mut sequential, count)?,
                expected,
                "{name} frame {pos}"
            );
        }
        reader.seek(frames as u64)?;
        assert!(reader.next_block()?.is_none());
    }
    Ok(())
}

#[test]
fn canceled_preparation_never_commits_a_partial_index_or_length() -> io::Result<()> {
    for name in ["blocks.webm", "coded.aac", "headerless.mp3"] {
        let path = fixture(name);
        let cache = PreparationCache::default();
        let calls = Cell::new(0);
        let alive = || {
            calls.set(calls.get() + 1);
            calls.get() < 12
        };
        let prepare = |active: &dyn Fn() -> bool| -> io::Result<u64> {
            MediaSource::open(&path)?
                .select_with_cache(None, Some(&cache), active)?
                .require_length_while(active)
        };
        assert_eq!(
            prepare(&alive).unwrap_err().kind(),
            io::ErrorKind::Interrupted
        );
        let length = prepare(&|| true)?;
        calls.set(0);
        assert_eq!(
            prepare(&alive)?,
            length,
            "{name} rescanned a prepared source"
        );
    }
    Ok(())
}

#[test]
fn shortened_containers_return_errors() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    for name in ["lossless.wv", "edit.m4a", "blocks.webm", "granules.opus"] {
        let bytes = fs::read(fixture(name))?;
        let path = dir.path().join(name);
        fs::write(&path, &bytes[..24])?;
        let result = MediaSource::open(&path)
            .and_then(|s| s.select(None))
            .and_then(|mut r| window(&mut r, 1));
        assert!(result.is_err(), "{name}");
    }
    for magic in [b"RF64", b"BW64", b"riff", b".snd"] {
        let path = dir.path().join("partial");
        fs::write(&path, [magic.as_slice(), &[0; 18]].concat())?;
        assert!(MediaSource::open(&path).is_err());
    }
    Ok(())
}

#[test]
fn identification_and_registration_precede_selection() -> io::Result<()> {
    for (name, codec, registered) in [
        ("identified.mka", "ac3", false),
        ("unqualified.mka", "aac", true),
    ] {
        let source = MediaSource::open(&fixture(name))?;
        let stream = source.streams().next().unwrap();
        assert_eq!(stream.codec, Some(codec));
        assert_eq!(stream.decoder.is_some(), registered);
        assert_eq!(stream.sample_rate, Some(48000));
        assert_eq!(stream.channel_layout.unwrap().count(), 1);
        assert!(stream.time_base.is_some());
        assert!(matches!(source.select(None),Err(e) if e.kind() == io::ErrorKind::Unsupported));
    }
    Ok(())
}

#[test]
fn extended_wave_containers_preserve_integer_samples_and_endpoints() -> io::Result<()> {
    for name in ["linear.bw64", "linear.w64", "linear.rf64"] {
        let mut reader = MediaSource::open(&fixture(name))?.select(None)?;
        assert_eq!(reader.length(), FrameLength::Declared(1536));
        for pos in [1535, 0, 621, 17] {
            reader.seek(pos)?;
            let sample = reader.next_block()?.unwrap().samples[0];
            let i = pos as f64;
            let integer = (8192. * (i * 11. / 67.).sin() + 1024. * (i * i / 100073.).sin()) as i16;
            assert_eq!(sample, f32::from(integer) / 32768.);
        }
    }
    Ok(())
}

#[test]
fn measured_length_is_invalidated_after_a_source_revision_changes() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("coded.aac");
    let bytes = fs::read(fixture("coded.aac"))?;
    fs::write(&path, &bytes)?;
    let cache = PreparationCache::default();
    let count = || {
        MediaSource::open(&path)?
            .select_with_cache(None, Some(&cache), &|| true)?
            .require_length()
    };
    let first = count()?;
    fs::write(&path, bytes.repeat(2))?;
    assert_eq!(count()?, first * 2);
    Ok(())
}
