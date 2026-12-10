//! Deterministic PCM fixtures for tests that need a real media file.

use std::path::Path;

/// The 16-bit stereo sample pair at frame `i` of every fixture.
pub fn sample(i: usize) -> [i16; 2] {
    [
        ((i * 173 % 32749) as i16) - 16374,
        ((i * 101 % 26339) as i16) - 13169,
    ]
}

/// Writes a 16-bit stereo WAV file of `frames` frames at `rate`.
pub fn stereo_wav(path: &Path, rate: u32, frames: usize) {
    let len = (frames * 4) as u32;
    let mut wav = Vec::with_capacity(44 + frames * 4);
    wav.extend(b"RIFF");
    wav.extend((len + 36).to_le_bytes());
    wav.extend(b"WAVEfmt ");
    wav.extend(16u32.to_le_bytes());
    wav.extend(1u16.to_le_bytes());
    wav.extend(2u16.to_le_bytes());
    wav.extend(rate.to_le_bytes());
    wav.extend((rate * 4).to_le_bytes());
    wav.extend(4u16.to_le_bytes());
    wav.extend(16u16.to_le_bytes());
    wav.extend(b"data");
    wav.extend(len.to_le_bytes());
    for i in 0..frames {
        for v in sample(i) {
            wav.extend(v.to_le_bytes());
        }
    }
    std::fs::write(path, wav).expect("write the WAV fixture");
}
