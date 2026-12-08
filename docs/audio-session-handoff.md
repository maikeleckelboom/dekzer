# Audio session and output handoff

Audio session and output routing shipped in PR #70. The qualification below applies to its integrated revision. [Integrated PR](https://github.com/maikeleckelboom/dekzer/pull/70) · [Integrated handoff](https://github.com/maikeleckelboom/dekzer/blob/0ab29b0e511d8861d0063790e11732d8feaba10b/docs/audio-session-handoff.md)

## Session and device policy

The previous transport lazily opened Kira’s default output. Kira 0.12.6 can fall back to the default device on explicit stream invalidation and panic during restart. Dekzer now uses Kira’s backend interface to hand one renderer to a prepared CPAL stream. The workspace owns the transport. Its worker owns selection, CUE bounds, play intent, gain, voices and listening credit. [Upstream recovery](https://docs.rs/kira/0.12.6/src/kira/backend/cpal/desktop/stream_manager.rs.html) · [Kira backend](https://docs.rs/kira/0.12.6/kira/backend/trait.Backend.html)

| Event | Policy |
| --- | --- |
| Startup | Follow the Windows console-role default unless the profile names a specific endpoint ID. A missing saved endpoint stays silent. |
| Selection or default change | Open the specific device in silence and verify callback readiness. The current route continues until acceptance. Failed replacements leave the working endpoint identified in the dialog. |
| Loss or renegotiation | Freeze at the committed renderer cursor. Keep queue, occurrence and play intent. Survey every two seconds, including while paused. An explicit selection waits for its own ID. Reopen failures back off to 32 seconds. Retry bypasses the delay. |
| Pause, mute, seek or Stop during recovery | Apply to session state. Fence old preparations and settle a parked gain before the first replacement sample. A pending pause ramp retires at its final rendered boundary. |
| Quit | Save the workspace and listening data, cancel preparation and join the workers outside shared locks. WASAPI stream retirement depends on the driver returning. |

Listening credit follows rendered source advances across CUE chapters. Hardware may discard a queued tail during retirement. Waveform presentation estimates source time from render spans. The master meter and spectrum read final application PCM after gain, clamp and mono/stereo mapping. [Signal path, clocks and extension points](playback-signal.md)

## Backend scope

WASAPI shared mode requests f32 at the endpoint mix rate and channel count. Unsupported configurations report the failed request. Higher-rate sources pass through Kira’s interpolator. Windows can convert the mix to the hardware format. Bit-perfect output, exclusive WASAPI, native integer passthrough, ASIO and synchronized independent outputs remain deferred. The reported callback period, observed frame count and driver-estimated presentation latency are separate measurements. [Windows device formats](https://learn.microsoft.com/en-us/windows/win32/coreaudio/device-formats) · [CPAL devices](https://docs.rs/cpal/0.18.2/cpal/traits/trait.DeviceTrait.html) · [CPAL features](https://docs.rs/crate/cpal/0.18.2/features)

## Verification and frontend handoff

- **Native selection.** At 144 DPI, silent playback switched from Realtek headphones to speakers at 48 kHz stereo f32, with a 480-frame period and a 9.3 ms callback handoff. Paused switches preserved 7.498 seconds and one occurrence credited for exactly that duration. Both policies survived restart. A saved absent ID stayed silent until explicit recovery. [Playing](evidence/audio-output/selected-while-playing.png) · [Unavailable](evidence/audio-output/absent-on-restart.png) · [Journey](../tools/qualify_audio_output.py)
- **Device and fault coverage.** The direct silent WASAPI run measured 10.8 ms to speakers and 22.1 ms back to headphones. Physical unplug and acoustic interruption remain unmeasured. Injected callbacks cover invalidation, refusal, competing opens, same-ID format changes, CUE history and a parked mute from the first resumed PCM sample. [Transport tests](../crates/audio/src/routing/tests.rs) · [Renderer tests](../crates/audio/src/output/tests.rs)
- **Background work.** A generated five-minute CUE yielded 363 rendered scrub motions with 32 waveform pages during audition and 6,456,576 spectral-analysis frames processed. Maximum pointer-to-render was 18.61 ms. Peak working set was 147.3 MiB. This run preceded the parked-gain correction. [Scrub journey](../tools/qualify_waveform_scrub.py)
- **Frontend ownership.** The application-menu dialog owns its controls and disclosure. Additional voices or subtracks can feed the existing master observation.
