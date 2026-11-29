use media_core::{ChannelLayout, MediaSource, is_music_path};
use std::{
    fs::File,
    io::{self, Seek, SeekFrom, Write},
    path::Path,
};

fn write_au(path: &Path, amplitude: i16) -> io::Result<()> {
    let mut f = File::create(path)?;
    f.write_all(b".snd")?;
    for field in [24u32, 48000 * 2, 3, 48000, 1] {
        f.write_all(&field.to_be_bytes())?;
    }
    for i in 0..48000 {
        f.write_all(&(amplitude + (i % 1201) as i16).to_be_bytes())?;
    }
    Ok(())
}

#[test]
fn repeated_source_seeks_preserve_opened_object_and_channels() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("untitled");
    write_au(&path, -350)?;
    let mut file = File::open(&path)?;
    file.seek(SeekFrom::End(-12))?;
    let source = MediaSource::from_file(file)?;
    assert_eq!(source.revision().bytes, 96024);
    assert_eq!(source.container(), "au");
    assert_eq!(source.streams().count(), 1);
    std::fs::rename(&path, dir.path().join("original"))?;
    write_au(&path, 125)?;
    let mut original = source.select(None)?;
    let mut replacement = MediaSource::open(&path)?.select(None)?;
    assert_eq!(original.require_length()?, 48000);
    for first in [47999, 4097, 24, 8050, 0, 201, 48000, 47999] {
        original.seek(first)?;
        replacement.seek(first)?;
        if first == 48000 {
            assert!(original.next_block()?.is_none());
            continue;
        }
        for (reader, amplitude) in [(&mut original, -350), (&mut replacement, 125)] {
            let block = reader.next_block()?.unwrap();
            assert_eq!(block.first_frame, first);
            assert_eq!(block.layout, ChannelLayout::Speakers(4));
            for (i, &sample) in block.samples.iter().enumerate() {
                let n = amplitude + ((first + i as u64) % 1201) as i16;
                assert_eq!(sample, f32::from(n) / 32768.);
            }
        }
    }
    Ok(())
}

#[test]
fn import_candidates_and_explicit_open_have_independent_policies() -> io::Result<()> {
    for ext in ["mka", "M4B", "AIFC", "W64", "Au", "Wv"] {
        assert!(is_music_path(&Path::new("music").with_extension(ext)));
    }
    for name in ["film.mp4", "film.mkv", "film.webm", "film.mov", "unknown"] {
        assert!(!is_music_path(Path::new(name)));
    }
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("film.mp4");
    write_au(&path, 0)?;
    assert_eq!(MediaSource::open(&path)?.container(), "au");
    assert!(
        matches!(MediaSource::open(&path)?.select_while(None,&||false),Err(e) if e.kind()==io::ErrorKind::Interrupted)
    );
    assert!(MediaSource::open(&path)?.select(Some(42)).is_err());
    std::fs::OpenOptions::new()
        .write(true)
        .open(&path)?
        .set_len(90)?;
    assert!(MediaSource::open(&path).is_err());
    Ok(())
}

#[test]
fn surround_mix_routes_each_speaker_with_shared_headroom() {
    let matrix = ChannelLayout::Speakers(0x3f).stereo_mix().unwrap();
    let gain = 1. / (1. + 2. * std::f32::consts::FRAC_1_SQRT_2);
    assert_eq!(matrix[0], [gain, 0.]);
    assert_eq!(matrix[1], [0., gain]);
    assert_eq!(matrix[2][0], matrix[2][1]);
    assert_eq!(matrix[3], [0., 0.]);
    assert_eq!(matrix[4], [matrix[2][0], 0.]);
    assert_eq!(matrix[5], [0., matrix[2][1]]);
    assert!((matrix.iter().map(|row| row[0]).sum::<f32>() - 1.).abs() < 1e-6);
    assert!(ChannelLayout::Discrete(6).stereo_mix().is_err());
}
