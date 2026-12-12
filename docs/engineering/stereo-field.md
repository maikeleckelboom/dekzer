# Stereo Field

The Stereo Field shows how the two channels of what is heard relate, sample
by sample. It draws on the GPU at a paced display rate. Its measures are
defined below. This page is the authority for its representations,
signal path, light model, persistence and measures.

## Signal path

The output callback stamps each capture block with the time its first frame
is heard: the render callback's start plus the frame's offset in its buffer.
Points carry that time to the screen. The callback only copies into the
capture ring, as before.

The `dekzer-spectrum` worker groups every open field by its `Signal`: whether
it splits bands and whether it reconstructs the trace. For each group it runs
one `Analysis` and pushes each block's `Chunk` into every panel's `Feed`.

- A `Feed` is a preallocated ring of 48 chunks behind a mutex held only for a
  copy. When a panel falls behind, the worker overwrites the oldest chunk and
  counts a drop.
- A panel consumes only the points heard by its frame's sample time. Points
  are never shown early, and late frames catch up with exact weights.

**Bands** use the spectral waveform's crossovers, 200 Hz and 2.5 kHz. Each
crossover is a Linkwitz–Riley 4th-order filter, two Butterworth sections,
applied identically to both channels. The channel relationship within a band
is therefore preserved sample by sample. A continuity break or a rate change
restarts the filters.

**Trace reconstruction** interpolates four points per sample with a
Kaiser-windowed sinc (8 taps, β = 8). Phase zero reproduces the sample
exactly, and points are drawn four frames late with their own heard time.
On a 600 px plot, path-weighted error was measured at:

| Material | 1× | 2× | 4× | 8× |
|---|---|---|---|---|
| Dense mastered fixture | 6.8 px | 2.1 px | 0.69 px | 0.62 px |
| Dense hard dance master | 2.9 px | 0.76 px | 0.19 px | 0.06 px |

4× is the knee of that curve. Points mode draws raw samples without
reconstruction.

**Silence.** Digital silence (both channels exactly zero) lifts the pen.
When reconstructing, so do the first eight frames after a break, until the
interpolator has its window.

## Representations

| Representation | x | y | Full scale |
|---|---|---|---|
| Goniometer · mid / side | (R − L) / 2 | (L + R) / 2 | The diamond \|x\| + \|y\| = 1 |
| Lissajous · left / right | R | L | The square |
| Polar level · folded | see below | see below | The upper half-disc |

- **Goniometer:** left alone leans up and to the left, right alone up and to
  the right. Antiphase lies on the horizontal.
- **Lissajous:** the goniometer unrotated.
- **Display gain:** multiplies amplitude linearly. A point beyond full scale
  lifts the pen rather than piling up on the edge.

**Polar level.** Each pair `(x, y)` in the goniometer plane is folded so a
pair and its polarity inverse coincide (when `y < 0`, use `(−x, −y)`).

- **Angle:** `atan2(x, y)`. 0° is L = R, ±45° is one channel alone and ±90° is
  antiphase. The angle describes each sample's channel relationship. It is
  neither a perceived position nor a phase measurement.
- **Radius:** the pair's level `20 log10 √(x² + y²)`, from the floor at the
  center to 0 dB on the rim. Full-scale mono reaches the rim, and one channel
  alone at full scale sits at −3 dB. The range is 36, 48 or 60 dB.
- **Drawing:** always points, because a straight segment between two samples
  means nothing on a logarithmic radius.

## Light

Each point deposits **mass**, which is beam time.

- **Beam profile.** The beam is a Gaussian of σ = 0.5 to 0.75 logical px,
  depending on Glow.
- **Segments.** A trace segment deposits the line integral of the beam
  moving at constant speed: `G(d) · [Φ(s/σ) − Φ((s − L)/σ)] / L`. That
  conserves mass for any length and becomes the Gaussian dot as L → 0.
- **Normalization.** A point's base mass is `ln 2 · spacing / h`, so a beam
  parked in one place sums to one. Occupancy is the share of recent time the
  beam spent at each pixel.

**Persistence** is exact in elapsed time at any frame rate.

- **Epoch weights.** Instead of decaying the surface every frame, each point
  is weighted `2^((t − E) / h)` from an epoch E. Presentation scales by
  `2^(−(T − E) / h)`.
- **Renormalization.** A blend pass moves the epoch every 16 half-lives of
  the faster layer, so weights stay below 2¹⁶.
- **Surface layout.** One RGBA32F surface holds each band's slow light in
  red, green and blue, and the fast light of all bands in alpha. Half
  precision would silently stop accumulating faint light against a bright
  pixel.
- **What the setting names.** A persistence setting names the half-life of
  brightness. Brightness follows occupancy to the power γ = 0.5, so mass
  decays with half-life `h · γ`.
- **Choices.** 40, 80, 240 or 720 ms, or Layered: a 30 ms fast layer over
  a 300 ms phosphor (the default).

**Band light.** A band's light is its share of the signal's power, from the
band moments over 0.3 s. Without that, a band that only leaks a trace of
the signal would pile a whole share of light at the origin. Matched levels
shares equally.

**Presentation.** This follows the soft-knee multiresolution bloom of Pavel
Dobryakov's WebGL fluid simulation (MIT), without its fluid solver.

- **Radiance.** `Σ tint_b · (exposure · slow_b)^γ + heat · (exposure · fast)^γ`,
  in linear light. Exposure scales with plot size.
- **Glow.** A soft-knee prefilter (threshold and knee) feeds four half-size
  levels down and back up with additive 4-tap resampling. Luminous lifts the
  glow into encoded space before adding it.
- **Output.** A per-channel tone map `1 − e^(−c)`, then sRGB encoding. GPUI
  composites straight alpha in encoded space, so alpha is the largest encoded
  channel and color is the encoded value divided by it, with a 1/255 dither.
- **Colors.** The band tints are the spectral waveform's pure band colors:
  low red, mid green, high blue. Phosphor is a single cyan.

Shaders are compiled with FXC at build time (`build.rs`). The renderer draws
through `with_d3d11` on GPUI's device, saves and restores the rasterizer
state, and unbinds its targets and views before it returns.

## Frames and lifecycle

- **Pacing.** A drawn frame asks for the next through the shared Motion
  clock. Below the display rate, frames that are not due run only a
  next-frame callback: they draw nothing and present nothing. Frame rate
  offers 60 Hz, 120 Hz (default) and the display rate.
- **Hiding.** A hidden or minimized panel unsubscribes and releases every
  GPU resource.
- **Pause.** Detaching the feed lets the light fade at its own persistence.
  The last frame clears the surface and the clock stops.
- **Seeks and source changes.** A new playback epoch clears the light and
  the measures. A continuity break lifts the pen.
- **Settings changes.** Any setting that changes the meaning of the light
  clears it.
- **Device change.** A different device drops the renderer, and the next
  paint rebuilds it.
- **Resizing.** The light surface grows in 64-device-pixel steps around the
  plot, clipped by the panel.

## Measures

The measures are taken from the moments of each chunk, exponentially
weighted with a 0.3 s half-life. Below about −60 dBFS (mean power 1e-6) a
measure is not shown.

| Measure | Definition | Reads |
|---|---|---|
| Correlation | E[LR] / √(E[L²] E[R²]) | +1 mono, 0 uncorrelated, −1 antiphase |
| Width | S² / (M² + S²), with M = (L + R)/2 and S = (L − R)/2 | 0% mono, 50% uncorrelated or one channel, 100% antiphase |
| Balance | 10 log10(E[L²] / E[R²]) | the louder side, in dB |
| Mono | 10 log10(E[M²] / ((E[L²] + E[R²]) / 2)) | 0 dB mono, −3 dB uncorrelated, cancels for antiphase |

- **Meter.** The meter shows the whole signal's correlation and, with bands,
  each band's correlation in its color.
- **Warning color.** The needle turns warm only when side energy exceeds mid
  energy. This is the level-aware correlation
  `2E[LR] / (E[L²] + E[R²]) = 1 − 2 · Width` below zero, the point where a
  mono fold-down loses more than it would for uncorrelated channels. A quiet
  antiphase component alone does not trigger it, and no threshold is tuned.
- **Readings line.** The readings line repaints four times a second.

## Settings

Each instance saves its settings in the layout. Deserialization is lenient:
an unknown or invalid value falls back to its default alone.

- **Per-type preference.** Changing a setting also records it as the type's
  preference in the workspace (`workspace.preferences`, by panel key). A new
  instance without settings of its own starts from it, whether it is added
  or restored from a layout that predates its settings.
- **Restore Defaults** returns the instance, and with it the preference, to
  the application defaults.
- **Runtime state** is never saved. This covers the feed, freeze, light and
  measures.

Spectrum and Spectrogram share the preference mechanism.

## Evidence

Native qualification uses `tools/qualify_spectrum.py` (scenarios `field`,
`xy`, `polar`, `fields`, `hidden` and `--field-state`) and
`tools/qualify_instrument_settings.py`. Synthetic fixtures come from
`tools/stereo_field_fixtures.py`. Measurements and captures for each change
are kept outside the repository with the mission handoff.
