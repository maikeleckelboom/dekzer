//! Inclusive worker time for optimized qualification runs. The production
//! build compiles each scope to a zero-sized value and reads no clock.
#[derive(Clone, Copy)]
pub(crate) enum Stage {
    Admission,
    Verify,
    Open,
    Decode,
    Extract,
    Encode,
    Publish,
}

pub(crate) struct Timing {
    #[cfg(feature = "qualification")]
    measurement: Option<(Stage, std::time::Instant)>,
}

#[inline]
pub(crate) fn start(stage: Stage) -> Timing {
    #[cfg(feature = "qualification")]
    {
        Timing {
            measurement: enabled().then(|| (stage, std::time::Instant::now())),
        }
    }
    #[cfg(not(feature = "qualification"))]
    {
        let _ = stage;
        Timing {}
    }
}

#[cfg(feature = "qualification")]
fn enabled() -> bool {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ENABLED.get_or_init(|| std::env::var_os("DEKZER_ANALYSIS_TIMINGS").is_some())
}

#[cfg(feature = "qualification")]
static NANOS: [std::sync::atomic::AtomicU64; 7] =
    [const { std::sync::atomic::AtomicU64::new(0) }; 7];

#[cfg(feature = "qualification")]
impl Drop for Timing {
    fn drop(&mut self) {
        if let Some((stage, at)) = self.measurement {
            NANOS[stage as usize].fetch_add(
                at.elapsed().as_nanos() as u64,
                std::sync::atomic::Ordering::Relaxed,
            );
        }
    }
}

#[cfg(feature = "qualification")]
pub fn worker_microseconds() -> Option<[u64; 7]> {
    enabled().then(|| {
        std::array::from_fn(|i| NANOS[i].load(std::sync::atomic::Ordering::Relaxed) / 1000)
    })
}
