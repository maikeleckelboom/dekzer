# Playback signal and stereo levels

The transport bar’s **Master output** meter reads the program Dekzer hands to the selected endpoint. The two rows show RMS, sample peak and a one-second peak hold. A channel that reaches digital full scale lights the danger segment. The two accessible meter lanes report sample peak and RMS in dBFS. Right-clicking the meter shows a snapshot of both channels’ sample peaks at that instant. The fader reports the configured volume. [Meter design](design-foundations.md#shell)

## Observation point

| Stage | Owner and behavior |
| --- | --- |
| File and interval | The transport selects a recording and its logical CUE interval. Media Core opens the selected stream and resolves codec priming, padding and supported container edits. |
| Decode and PCM | Media Core returns source-channel f32 blocks. The playback adapter trims the interval and maps it to stereo Kira frames. Waveform preparation uses the same channel and timing policy with its own reader. [Source and channel contracts](media-core.md) |
| Ordinary playback | Kira’s decoder worker supplies a 16,384-source-frame ring. The streaming voice interpolates at the output rate, then applies its fade, transport volume and panning. A contiguous CUE run shares the decoder and voice. |
| Scrub audition | A separate worker prepares stereo pages in a nine-page pool. Pointer motion drives directional interpolation. The audition voice applies its 3 ms envelope and the same transport volume once. The normal voice pauses during audition. [Waveform scrubbing](waveform-scrubbing.md) |
| Master mix | Kira sums the routed voices and applies main-track gain, unity in production. Its renderer clamps L and R to ±1, then writes interleaved f32 samples. Mono receives their mean. Stereo and larger endpoints receive L and R in the first two channels and silence in any remaining channels. |
| Master observation | The backend borrows the final rendered channels. Meter, spectrum, spectrogram and stereo field share this point. Both display lanes show the single folded sample on mono hardware. With a private silent sink, observations see the program immediately before the sink substitutes zeros. |
| Endpoint | CPAL submits the buffer to WASAPI. Windows session volume, shared mixing, endpoint processing, transport to the hardware and acoustic output are downstream. |

The mixed-voice test produces (2.8, 0.5) before master gain. Half gain followed by clamping yields (1, 0.25) in both the meter and PCM capture. Mono yields 0.625. The streaming CUE fixture compares every rendered stereo sample across a chapter join. [Tests](../crates/audio/src/tests.rs) · [Kira streaming voice](https://docs.rs/kira/0.12.6/src/kira/sound/streaming/sound.rs.html) · [Main track](https://docs.rs/kira/0.12.6/src/kira/track/main.rs.html) · [Output renderer](https://docs.rs/kira/0.12.6/src/kira/backend/renderer.rs.html)

## Measurement and publication

The committed route owns one output tap. A candidate stream can open in silence while the current tap continues to publish. The control thread retires the previous callback before attaching a replacement writer. Construction allocates the SPSC ring outside rendering and resets the observation epoch. Each callback checks independent atomic demand for levels and PCM. With demand, it projects the endpoint channels into fixed-size stereo blocks for the requested observers. With neither subscriber it skips projection. Optional silence substitution fills only the device buffer.

At each output rate the bucket size is the nearest whole frame to 25 ms. Four consecutive buckets give approximately 100 ms of RMS and sample peak, updated every bucket. At 48 kHz that is exactly 4,800 frames with a 1,200-frame hop. At 44.1 kHz it is 4,412 frames with a 1,103-frame hop. Startup uses the available completed buckets and their actual frame count. An incomplete bucket carries across callbacks. A new voice, a replacement route or a first subscriber starts fresh. Contiguous CUE chapters keep the same voice and measurement history.

Each channel accumulates squares in f64. RMS is the square root of their mean and sample peak is the largest absolute sample. Forty peak buckets supply a rolling one-second hold on the audio clock, so brief overloads survive a missed UI refresh. Non-finite samples contribute zero energy and peak to the affected channel, retaining their frame in the denominator. The observer preserves the original sample bits. The UI converts amplitude using `20 × log10(amplitude)`. Silence measures −∞ dBFS. The display spans −60 to 0 dBFS and applies immediate attack and a 36 dB/s visual release. Kira clamps the program samples to full scale before measurement. These are sample-domain measurements. True peak needs oversampling and LUFS needs its own weighting and integration.

One writer publishes the six f32 levels in three atomic stereo pairs, with a measurement epoch and an even/odd version. Sequentially consistent atomic operations establish a single ordering. A reader takes one bounded snapshot and can skip a refresh that overlaps a write. All readers share the latest publication and can run at different rates. Reference counting, subscription changes and GPUI work run outside sample processing.

The meter uses the existing visible transport updates (up to 25 Hz) and repaints when a segment changes. Pausing or stopping clears the display. Muting follows the gain tween to silence. Pausing or minimizing the window releases its subscription. The waveform retains its own playhead and analysis invalidation schedule. The accessible window path renders its descendants directly.

## Extending the signal path

A new playable source can supply a Kira sound with its own bounded preparation worker, as the streaming and audition voices do today. Route it to the main track for inclusion in the master program. Kira subtracks group sources that need common processing or gain. Effects on those tracks run before the master clamp and final observation. The endpoint receives a completed mix and owns no recording or queue state.

An additional level display can hold its own `SignalMonitor::subscribe()` reader and call `latest()` at its own cadence. Dropping it releases demand. Measurements that require PCM can use the existing bounded stereo capture and analysis worker. Spectrum panels share this worker and own their display settings. [Capture, calibration and presentation](realtime-spectrum.md)

## Time, buffering and contention

Source frame offsets are relative to the selected decoder interval. The streaming worker can decode substantially ahead of the renderer. The 16,384-frame ring spans about 371 ms at 44.1 kHz or 43 ms at 384 kHz. A gap between decoder calls can mean that the ring was full. Kira emits silence when it lacks sufficient frames to interpolate. Its public streaming API exposes neither an exact instantaneous fill gauge nor an underrun count.

The renderer observes the consumed source cursor and publishes bounded spans with callback timing. Waveform presentation interpolates those spans. Listening credit follows the ordinary voice’s committed source advance, including a pause ramp that finishes during a grab. An output gap and the audition voice earn zero credit. Live spectrum and meter frame numbers count output-rate samples at the tap. Endpoint timestamps supplied by the driver estimate when the output device will present a submitted buffer.

The decoder, waveform preparation, protected source verification, and analysis scheduler run outside the render callback. Scrub scanning handles at most three incoming PCM pages per render call. The control thread cancels its worker and joins it after releasing the plan lock. A same-source series of gestures can reuse one decoder, preserving responsiveness across pointer movements. Verified source identity reuse in background analysis requires overlapping protected file leases. [Media Core](media-core.md)

## Windows qualification

The [audio session handoff](audio-session-handoff.md) records output transitions, format and gain coverage, and private-desktop results. The [playback qualification](playback-qualification.md) covers the earlier signal graph, native screenshots and measurement fixtures.
