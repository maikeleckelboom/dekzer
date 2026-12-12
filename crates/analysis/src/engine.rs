use crate::{
    Target, center_residual, spectral, spectral_summary,
    target::Spec,
    worker::{Execution, Job},
};
use anyhow::{Result, ensure};

#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
#[repr(i64)]
pub enum Output {
    SpectralPreview = 1,
    WaveformOverview = 2,
    CenterResidual = 3,
    SpectralSummary = 4,
    Music = 5,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum EngineId {
    WaveformNative,
    CenterResidual,
    SpectralSummary,
    Music,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PcmAccess {
    None,
    SingleInterval,
    SharedIntervals,
}

/// Static in-process adapter. Identity, settings and input interpretation are
/// versioned together by the producer. Resource admission precedes execution.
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
    pub pcm: PcmAccess,
    #[serde(skip)]
    pub(crate) version: fn() -> String,
    #[serde(skip)]
    pub(crate) validate_target: fn(&Target) -> Result<()>,
    #[serde(skip)]
    pub(crate) validate_payload: fn(&Spec, Output, &[u8]) -> Result<()>,
    #[serde(skip)]
    pub(crate) run: fn(&Execution<'_>, &[Job]) -> Result<()>,
}

impl Engine {
    /// The engine's revision and the decoder revision it computed from.
    pub fn producer(&self) -> String {
        producer((self.version)(), media_core::DECODE_REVISION)
    }

    fn admit(&self) -> Result<()> {
        ensure!(
            self.cpu_lanes == 1
                && self.model_bytes
                    == match self.id {
                        EngineId::Music => musical_intelligence::MODEL_BYTES,
                        _ => 0,
                    }
                && self.gpu_bytes == 0,
            "Unsupported resource requirements for {}: {} CPU lanes, {} model bytes, {} GPU bytes",
            self.name,
            self.cpu_lanes,
            self.model_bytes,
            self.gpu_bytes
        );
        Ok(())
    }

    pub(crate) fn execute(&self, execution: &Execution<'_>, jobs: &[Job]) -> Result<()> {
        self.admit()?;
        (self.run)(execution, jobs)
    }
}

/// Every producer carries the decoder revision, including the first one.
/// Changing it therefore changes every affected recipe key.
fn producer(revision: String, decode: u32) -> String {
    format!("{revision}+decode{decode}")
}

pub const ENGINES: &[Engine] = &[
    spectral::ENGINE,
    center_residual::ENGINE,
    spectral_summary::ENGINE,
    crate::music::ENGINE,
];

/// Default batch only. Musical analysis requires an explicit request.
pub const TRACK_PRODUCTS: [Output; 3] = [
    Output::SpectralPreview,
    Output::WaveformOverview,
    Output::SpectralSummary,
];

/// Products available to request individually or inspect.
pub fn track_products() -> impl Iterator<Item = Output> {
    TRACK_PRODUCTS.into_iter().chain([Output::Music])
}

impl Output {
    pub fn engine(self) -> &'static Engine {
        ENGINES
            .iter()
            .find(|e| e.outputs.contains(&self))
            .expect("Every output requires a registered engine")
    }

    pub(crate) fn from_stored(id: i64) -> Option<Self> {
        ENGINES
            .iter()
            .flat_map(|engine| engine.outputs.iter().copied())
            .find(|&output| output as i64 == id)
    }

    /// Validate the requested product against the selected stream timeline.
    /// Source accessibility and disk budget are evaluated again at execution.
    pub fn validate(self, target: &Target) -> Result<()> {
        let engine = self.engine();
        engine.admit()?;
        (engine.validate_target)(target)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn every_producer_names_its_decoder_revision() {
        for engine in ENGINES {
            let revision = (engine.version)();
            assert_eq!(producer(revision.clone(), 1), format!("{revision}+decode1"));
            assert_ne!(producer(revision.clone(), 2), producer(revision.clone(), 1));
            assert_ne!(producer(revision.clone(), 2), producer(revision, 3));
        }
    }

    #[test]
    fn registered_engines_and_outputs_are_unique_and_dependencies_are_acyclic() {
        fn visit(engine: &Engine, path: &mut Vec<EngineId>) {
            assert!(
                !path.contains(&engine.id),
                "Dependency cycle through {:?}",
                engine.id
            );
            path.push(engine.id);
            for &input in engine.dependencies {
                visit(input.engine(), path);
            }
            path.pop();
        }
        let mut names = HashSet::new();
        let mut ids = Vec::new();
        let mut products = HashSet::new();
        for engine in ENGINES {
            assert!(names.insert(engine.name));
            assert!(!ids.contains(&engine.id));
            ids.push(engine.id);
            assert!(!engine.outputs.is_empty());
            for &product in engine.outputs {
                assert!(products.insert(product as i64));
                assert_eq!(Output::from_stored(product as i64), Some(product));
                assert_eq!(product.engine().id, engine.id);
            }
            visit(engine, &mut Vec::new());
        }
    }
}
