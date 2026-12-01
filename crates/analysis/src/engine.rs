use crate::{MAX_REGIONAL_FRAMES, Target};
use anyhow::{Result, ensure};
use waveform_core::evidence_codec;

#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
#[repr(i64)]
pub enum Output {
    SpectralPreview = 1,
    WaveformOverview = 2,
    RegionalStems = 3,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum EngineId {
    WaveformNative,
    RegionalSeparator,
}

#[derive(Clone, Copy, Debug, serde::Serialize)]
pub struct Engine {
    pub id: EngineId,
    pub name: &'static str,
    pub outputs: &'static [Output],
    pub progress_unit: &'static str,
    pub interruption: &'static str,
    pub checkpointed: bool,
    pub inputs: &'static str,
    pub dependencies: &'static [Output],
    pub cpu_lanes: usize,
    pub model_bytes: usize,
    pub gpu_bytes: usize,
}
impl Engine {
    pub fn producer(&self) -> String {
        match self.id {
            EngineId::WaveformNative => format!(
                "wf-native-{}-{}-{}-compact1-mix1-timeline2",
                waveform_core::ANALYSIS_REVISION,
                waveform_core::thumbnail::THUMBNAIL_REVISION,
                evidence_codec::FORMAT_VERSION
            ),
            EngineId::RegionalSeparator => "mid-residual-overlap1-mix1-timeline2".into(),
        }
    }
}
/// Both built-ins consume source-rate stereo PCM, use a single CPU lane and need
/// no model, GPU or artifact dependency. Detail and playback have separate capacity.
pub const ENGINES: &[Engine] = &[
    Engine {
        id: EngineId::WaveformNative,
        name: "spectral",
        outputs: &[Output::SpectralPreview, Output::WaveformOverview],
        progress_unit: "source frames",
        interruption: "decoder block",
        checkpointed: false,
        inputs: "selected source-rate stereo stream interval",
        dependencies: &[],
        cpu_lanes: 1,
        model_bytes: 0,
        gpu_bytes: 0,
    },
    Engine {
        id: EngineId::RegionalSeparator,
        name: "regional-stems",
        outputs: &[Output::RegionalStems],
        progress_unit: "model windows",
        interruption: "window or decoder block",
        checkpointed: true,
        inputs: "source-rate stereo windows on the global overlap grid",
        dependencies: &[],
        cpu_lanes: 1,
        model_bytes: 0,
        gpu_bytes: 0,
    },
];
impl Output {
    pub fn engine(self) -> &'static Engine {
        match self {
            Self::RegionalStems => &ENGINES[1],
            _ => &ENGINES[0],
        }
    }
}

impl Output {
    /// Validate the requested product against the selected stream timeline.
    /// Source accessibility and disk budget are evaluated again at execution.
    pub fn validate(self, target: &Target) -> Result<()> {
        match self {
            Self::SpectralPreview | Self::WaveformOverview => {
                target.spec.thumbnail_key()?.measurement().validate()?
            }
            Self::RegionalStems => ensure!(
                target.spec.end - target.spec.first <= MAX_REGIONAL_FRAMES,
                "Stem request exceeds the regional frame limit"
            ),
        }
        Ok(())
    }
}
