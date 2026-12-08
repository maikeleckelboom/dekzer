//! Waveform: detail evidence, the overview surface, the shared frame motion
//! and waveform qualification.

pub(crate) mod detail;
pub(crate) mod motion;
pub(crate) mod overview;
#[cfg(all(windows, feature = "qualification"))]
pub(crate) mod qualification;
