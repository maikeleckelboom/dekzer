//! Waveform evidence read from Track programs.

use crate::waveform_source;
use library_core::{
    cache::Cache,
    library::{DiscContext, Track},
    timeline::Program,
};
use media_core::fixtures::stereo_wav as fixture;
use std::{fs, sync::Arc};

#[test]
fn detail_coordinates_cross_chapters_and_changed_sources_are_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("stereo.wav");
    let rate = 32000;
    let frames = rate as usize;
    fixture(&path, rate, frames);
    let mut wav = fs::read(&path).unwrap();
    wav[44..].fill(0);
    let boundary = library_core::playback_reader::cue_tick_frame(1, rate);
    let offset = 44 + (boundary - 1) * 4;
    wav[offset..offset + 4].copy_from_slice(&[0xff, 0x7f, 0x00, 0x80]);
    fs::write(&path, &wav).unwrap();
    let cue = dir.path().join("s.cue");
    fs::write(&cue,"FILE stereo.wav WAVE\nTRACK 01 AUDIO\nINDEX 01 00:00:00\nTRACK 02 AUDIO\nINDEX 01 00:00:01").unwrap();
    let track = Arc::new(library_core::cue::read(&cue).unwrap().pop().unwrap());
    let cache = Cache::open(dir.path()).unwrap();
    let p = Program::resolve(&track, DiscContext::Inferred, Some(&cache)).unwrap();
    let source = &p.segments[0].source;
    let exact = waveform_source::Evidence {
        playable: 0..source.frames,
        plan: waveform_core::analysis::Plan {
            start_frame: boundary - 1,
            end_frame: boundary + 1,
            frames_per_column: 32,
            leaf_frames: Some(32),
            octave: None,
            overview: false,
            fallback_energy: false,
            preview: false,
        },
    };
    let page = waveform_source::load(source, &exact, &mut None, &|| true).unwrap();
    let mut reader = None;
    let cached =
        waveform_source::load(&p.segments[1].source, &exact, &mut reader, &|| true).unwrap();
    let leaf = cached.leaves().unwrap();
    let offset = (boundary - 1 - leaf.first_cell_frame()) as u32;
    assert_eq!(leaf.witnesses(0), [offset; 2]);
    assert_eq!(leaf.bounds()[0], -1.0);
    assert!(leaf.bounds()[1] > 0.99);
    assert_eq!(leaf.bounds(), page.leaves().unwrap().bounds());
    let next_chapter = waveform_source::Evidence {
        playable: p.segments[1].frames.clone(),
        plan: waveform_core::analysis::Plan::overview(rate, p.segments[1].frames.len(), 128),
    };
    let silent = waveform_source::load(source, &next_chapter, &mut reader, &|| true).unwrap();
    assert!(silent.facts().iter().all(|value| *value == 0.0));
    let samples =
        waveform_source::samples(source, boundary - 1..boundary + 1, &mut reader, &|| true)
            .unwrap();
    assert_eq!(samples[0].right, -1.);
    assert!(samples[0].left > 0.99);
    assert_eq!([samples[1].left, samples[1].right], [0., 0.]);
    fixture(&path, rate, frames + 1);
    assert!(!p.unchanged());
    assert!(waveform_source::load(source, &exact, &mut None, &|| true).is_err());
    let changed = Program::resolve(&track, DiscContext::Inferred, Some(&cache)).unwrap();
    assert!(
        waveform_source::load(&changed.segments[0].source, &exact, &mut None, &|| false).is_err()
    );
}

#[test]
fn spectral_pages_agree_from_a_seek_and_sequential_decode() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("stereo.wav");
    fixture(&path, 8000, 48000);
    let track = Arc::new(Track::file(path));
    let program = Program::resolve(&track, DiscContext::Inferred, None).unwrap();
    let source = &program.segments[0].source;
    let mut decoder = None;
    let request = |start_frame, end_frame| waveform_source::Evidence {
        playable: 0..source.frames,
        plan: waveform_core::analysis::Plan {
            start_frame,
            end_frame,
            frames_per_column: 256,
            leaf_frames: Some(32),
            octave: Some(waveform_core::analysis::Spectrum::Blackman),
            overview: false,
            fallback_energy: false,
            preview: false,
        },
    };
    waveform_source::load(source, &request(0, 32000), &mut decoder, &|| true).unwrap();
    let next = request(32000, 48000);
    let sequential = waveform_source::load(source, &next, &mut decoder, &|| true).unwrap();
    let seek = waveform_source::load(source, &next, &mut None, &|| true).unwrap();
    assert_eq!(
        sequential.leaves().unwrap().offsets(),
        seek.leaves().unwrap().offsets()
    );
    assert_eq!(
        sequential.octave().unwrap().powers(),
        seek.octave().unwrap().powers()
    );
}

#[test]
fn coarse_unaligned_leaves_keep_true_extrema_after_an_evidence_round_trip() {
    use waveform_core::analysis::{Plan, Spectrum};
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("source.wav");
    fixture(&path, 96_000, 11_231);
    let program =
        Program::resolve(&Arc::new(Track::file(path)), DiscContext::Inferred, None).unwrap();
    let source = &program.segments[0].source;
    let request = waveform_source::Evidence {
        playable: 117..11_169,
        plan: Plan {
            start_frame: 51,
            end_frame: 9701,
            frames_per_column: 1024,
            leaf_frames: Some(512),
            octave: Some(Spectrum::Blackman),
            overview: false,
            fallback_energy: false,
            preview: false,
        },
    };
    let page = waveform_source::load(source, &request, &mut None, &|| true).unwrap();
    let samples = waveform_source::samples(source, 168..9818, &mut None, &|| true).unwrap();
    let detail = page.leaves().unwrap();
    for (index, bounds) in detail.bounds().as_chunks::<2>().0.iter().enumerate() {
        let first = detail.first_cell_frame() + index * detail.leaf_frames();
        let begin = first.max(168) - 168;
        let end = (first + detail.leaf_frames()).min(9818) - 168;
        let extrema = samples[begin..end].iter().fold(
            [f32::INFINITY, f32::NEG_INFINITY],
            |[lo, hi], frame| {
                [
                    lo.min(frame.left.min(frame.right)),
                    hi.max(frame.left.max(frame.right)),
                ]
            },
        );
        assert_eq!(*bounds, extrema);
        let [a, b] = detail
            .witnesses(index)
            .map(|offset| samples[first + offset as usize - 168]);
        assert_eq!(a.left.min(a.right), extrema[0]);
        assert_eq!(b.left.max(b.right), extrema[1]);
    }
    let engine = request.request().unwrap();
    let record = waveform_core::evidence_codec::encode(&page, &engine).unwrap();
    let cached = waveform_core::evidence_codec::decode(&record, &engine).unwrap();
    assert_eq!(cached.pooled_spectrum(), page.pooled_spectrum());
    assert_eq!(cached.leaves().unwrap().offsets(), detail.offsets());
    assert!(
        page.pooled_spectrum()
            .unwrap()
            .iter()
            .any(|power| *power > 0.)
    );
}

#[cfg(windows)]
#[test]
fn replacing_a_source_with_the_same_length_and_time_invalidates_wave_pages() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("source.wav");
    let replacement = dir.path().join("replacement.wav");
    fixture(&path, 8000, 8000);
    let track = Arc::new(Track::file(path.clone()));
    let cache = Cache::open(dir.path()).unwrap();
    let resolve = || Program::resolve(&track, DiscContext::Inferred, Some(&cache)).unwrap();
    let original = resolve();
    let source = &original.segments[0].source;
    assert!(source.object.is_some());
    let request = waveform_source::Evidence {
        playable: 0..source.frames,
        plan: waveform_core::analysis::Plan::overview(source.rate, source.frames, 128),
    };
    let old_page = waveform_source::load(source, &request, &mut None, &|| true).unwrap();
    let mut bytes = fs::read(&path).unwrap();
    bytes[44..].fill(0);
    fs::write(&replacement, bytes).unwrap();
    let modified = fs::metadata(&path).unwrap().modified().unwrap();
    fs::File::options()
        .write(true)
        .open(&replacement)
        .unwrap()
        .set_times(fs::FileTimes::new().set_modified(modified))
        .unwrap();
    fs::rename(&path, dir.path().join("retained.wav")).unwrap();
    fs::rename(&replacement, &path).unwrap();
    assert!(!original.unchanged());
    let new = resolve();
    let changed = &new.segments[0].source;
    assert_eq!(source.stamp, changed.stamp);
    assert_ne!(source.object, changed.object);
    let new_page = waveform_source::load(changed, &request, &mut None, &|| true).unwrap();
    assert!(old_page.facts().iter().any(|m| *m != 0.));
    assert!(new_page.facts().iter().all(|m| *m == 0.));
}
