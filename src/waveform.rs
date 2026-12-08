//! Waveform: detail evidence, the overview surface and waveform qualification.

pub(crate) mod overview;
pub(crate) mod waveform_detail;
#[cfg(all(windows, feature = "qualification"))]
pub(crate) mod waveform_qualification;
