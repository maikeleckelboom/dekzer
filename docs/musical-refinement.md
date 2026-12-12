# Musical grid refinement

The revised grid recovers beats and more often finds bar one. It still needs inspection. On twelve new full recordings the gain in usable windows was small, the grid was more fragmented and **none** passed every window. These results support assisted preparation. They do not establish hands-free synchronization.

## Design of the comparison

The [first evaluation](musical-evaluation.md) remains unchanged. Treat every one of those recordings, including the original test split, as development material from here on. This round used the same reference sources and annotation revisions. The [new partition](evidence/musical-intelligence/refinement-cohort.csv) was fixed before decoder selection. Its SHA-256 with LF endings is `0bd817b29b50475c4f9292c040d99df61b288a47b4db0b7268bc6a0895ae3806`.

- From RWC Genre, add 16 complete recordings, four for selection and twelve reserved. Include very fast pulses and nonuniform timing. No artist-disjointness or pretraining exclusion claim.
- Exclude prior GiantSteps IDs, file checksums and normalized artist or title matches where available. Visit checksum files by ascending SHA-256 of `dk137-r2:` plus the filename stem. Take 36 GiantSteps+ keys with confidence 2, then 48 positive v2 tempos, first 12 at most 100 BPM, next 16 at least 160, remainder unrestricted. Alternate validation and reserved in each task. This deliberate sampling changes the error mix. Do not compare the mean directly with the earlier split.
- Freeze production rules and metrics before running the 12/24/18 reserved items. No skips. Use paired differences of recording scores and percentile intervals from 10,000 paired bootstrap resamples, generator seed 137. Small, selected samples limit inference. All these items are now consumed.
- Use the independent Rust PCM host, mono FFmpeg at 22,050 Hz. Check matching input SHA-256, raw detections and key output for the two interpreters. Confirm the instrumented earlier decoder against its existing outputs. Use one-to-one `mir_eval` matches including intros, tails and gaps. All scores below are macro means unless explicitly pooled.

## Where the old grid lost beats

On the 17 original and four added development recordings, feed each student context to both extractors. The original Rust peaks use a .32 threshold, 200 ms separation and a nearby downbeat score. The comparison uses SciPy maxima at .5 with ten frames separation and independent downbeat maxima at .3 with 35 frames separation. The last three stages reuse the exact same tiled peaks and old meter decisions. The new interpreter receives identical student output. [Per-recording stages](evidence/musical-intelligence/refinement-contexts.csv) and [operational grids](evidence/musical-intelligence/refinement-grids.csv) retain the failures.

| Context and stage | Beat F1 at 20 / 50 / 70 ms | Downbeat F1 at 70 ms |
| --- | --- | --- |
| Full, independent maxima | .721 / .838 / .849 | .655 |
| Full, Rust peaks | .731 / .859 / .872 | .648 |
| 24 s, no overlap, Rust peaks | .723 / .854 / .869 | .605 |
| 24 s, 8 s context, independent maxima | .722 / .843 / .854 | .647 |
| Same tiles, Rust peaks | .727 / .859 / .873 | .636 |
| Old accepted runs and meter, raw times | .709 / .826 / .837 | .527 |
| Old fitted times | .703 / .825 / .837 | .528 |
| Old attack adjustment | .695 / .825 / .837 | .528 |
| Revised runs, meter and existing fit | .707 / .845 / .858 | .673 |
| Offline Beat This! final0 | .748 / .900 / .916 | .821 |

Tiling costs little beat recall here, but bar estimates are context-sensitive. Reproducing the production tail mattered. A final remainder shorter than eight seconds shares the preceding tile buffer. Using only eight seconds of left context there changed the last detections on G013. With the actual context, the probe reproduced every original peak and fitted anchor on all 17.

Filtering accounted for the largest loss. At 70 ms the original rule raised precision from .877 to .888 while recall fell from .886 to .822. Unfiltered maxima provide no meter continuity or safe interpolation contract. Require repeated evidence, but allow a wider period change and shorter groups. A uniform .40 threshold created a false grid on a negative fixture. Require .55 on groups of three or four. Silence, noise, a steady tone, glide, three impulses and the negative fixture yield no grid. Fitting and attack adjustment still trade tight event matches for a steadier clock and onset alignment. Retain the adjustment for the controlled attack case. Revisit it on independent transient annotations.

Repeated harmony changes give another cue when accents favor the backbeat. A first version that always used tonal evidence reduced synthetic downbeat F1 from .993 to .331. Require sustained pitch evidence inside the run, compare two- and four-period neighborhoods and bound the contribution by repeated model support. Across nine generated schedules the final change preserves .993 downbeat F1 and changes beat F1 at 20 ms from .997 to .999. Different sections can represent different meters. There is no within-run meter change detector.

## Fresh complete recordings

| Metric | Earlier grid | Revised grid | Offline reference |
| --- | ---: | ---: | ---: |
| Beat F1 at 20 / 50 / 70 ms | .608 / .741 / .749 | .634 / .771 / .780 | .722 / .851 / .863 |
| Downbeat F1 at 20 / 50 / 70 ms | .335 / .411 / .416 | .473 / .575 / .582 | .751 / .865 / .878 |
| Downbeat precision / recall at 70 ms | .555 / .380 | .772 / .516 | .861 / .911 |
| Correct phase among attached proposals, pooled | 513/712 | 676/820 | 1,335/1,602 |
| CMLc / CMLt | .250 / .546 | .248 / .564 | .345 / .614 |
| Interpolable duration | 73.5% | 77.9% | No section contract |
| Sections, total | 242 | 369 | — |
| Usable windows | 39.2% | 39.7% | 52.0% |
| All windows usable | 0/12 | 0/12 | 1/12 |
| Contiguous failing regions, total | 45 | 49 | 34 |
| Longest uninterrupted matched beat run / reference length | .225 | .236 | .387 |

Attach proposed bar starts to reference beats within 70 ms and test whether the matched beat starts a reference bar. Unattached proposals still count against downbeat F1. Divide the reference into 16-beat windows including the tail. Assign predicted events to windows by nearest reference time. Require at least 90% precision and recall at 50 ms in each. Consecutive failed windows count as one problem region. This is a review burden proxy. One correction can affect many windows, or a single window can need several corrections.

- Beat F1 at 70 ms gained .031 (95% interval .017 to .048, ten gains, one tie, one loss). Downbeat F1 gained .166 (.016 to .339, six gains, two ties, four losses). Usable fraction gained .005 (−.010 to .018). Failing regions rose by .33 per recording (.08 to .58). More events and a better average do not demonstrate less editing.
- Among 6,448 reference beats, misses fell from 2,454 to 2,100 and extras rose from 748 to 856. Among matches, mean absolute error changed from 13.07 to 12.87 ms and mean track p95 from 33.63 to 33.23 ms. Mean absolute change in median signed error between first and last matched deciles was 10.62 then 9.75 ms. A short matched run can hide severe drift elsewhere.
- Three revised grids had both at least 90% temporal coverage and mean raw strength at least .75. None had beat F1 below .70. This tiny subset is insufficient to calibrate trust. G005 proposed at least 80% of the reference bar count yet downbeat F1 fell from .586 to .419, with 156 BPM against roughly 78. G044 improved from .073 to .868, while its usable windows fell from .706 to .647.
- G029, G030 and G058B tracked roughly 203, 214 and 214 BPM with beat F1 .854, .913 and .785. G052 estimated 122 against a median interval near 231 BPM and covered only 30%. G071 had .357 beat F1 despite a close median tempo.

The separate [Beat This!](https://github.com/CPJKU/beat_this) reference used package 1.1.0, final0 SHA-256 `8c328b45f59d8dd3dff219253ff6a8d6482be57d0133a29140e2febbf8eb8331`, CPU, no DBN, same PCM. Its output is a comparator, never a label. The production network was distilled from this family. The gap warrants further model work before complicated postprocessing.

## Pulse level and private music

[Reserved tempo](evidence/musical-intelligence/refinement-tempo.csv) was unchanged at 17/24 within 1% and 19/24 within 4%, with full coverage. At most 100 BPM only one of six passed. The other five doubled. All ten middle and eight fast excerpts passed, including one at 192 BPM. The runner-up pulse rule surfaces about 70 next to 140 on item 3754674 (label 71). This is one useful alert, not a primary hit. The remaining four doubles have no alert. A sustained half-rate passage can also reflect an intentional change. Do not silently normalize by genre.

A separate private stress set used 14 complete hardcore recordings or individual continuous-CD chapters spanning 1995–2024. Before either decoder, inspect 16-second cadence estimates and choose pulse levels from a low-frequency onset trace. Keep chains of at least six attacks spaced within 30 ms of that period. Abstain on four items with conflicting rates. This supplies sparse, independent signal landmarks. It lacks human beat and bar labels and cannot measure precision. At 50 ms the earlier and revised grids covered 1,117 and 1,126 of 1,283 landmarks. On the 230 and 250 BPM examples, revised hits were 124/131 and 257/289. On a 171 BPM example neither matched any of 31 landmarks despite close BPM. The median nearest pulse was 110 ms late relative to those attacks. A different onset or offbeat is possible. The generated 190 BPM case had .992 beat F1 at 20 ms and 1.72 ms p95.

Full, independently annotated gabber recordings remain a gap. [Raveform](https://mir-aidj.github.io/raveform/) includes detailed EDM annotations, but the student used modified targets from this family. [osu2mir](https://arxiv.org/abs/2509.12667) offers game timing evidence. Neither a link nor a timing map verifies a licensed, edition-matched, training-disjoint recording. A further acceptance round needs new material, blind human taps with independent downbeat and pulse-level adjudication, and whole-recording edit logs.

## Key experiments

[Reserved keys](evidence/musical-intelligence/refinement-keys.csv) compare exact tonic and mode and the same weighted scoring as round one. Count abstentions as zero. Only the reference annotations were high confidence.

| Estimator | Exact on 18 | Weighted |
| --- | ---: | ---: |
| Production, both versions | 8 | .600 |
| Learned mean chroma templates | 11 | .733 |
| Learned mean, median and deviation | 10 | .667 |
| S-KEY, separate research run | 10 | .667 |

Production covered 15 of 18. Four wrong keys with a score gap of at least .100 were all fifths. The gap is uncalibrated. For the diagnostic templates fit a regularized multinomial logistic classifier with one pitch rotation per tonic, separately weighted modes and normalized temporal summaries on 110 previously scored items. Five-fold out-of-fold exact accuracy improved from .618 to .709 and .736, but major hits fell from 12/22 to 1/22 and 7/22. Reject this class imbalance trade.

After scoring, run [S-KEY, Kong et al., ICASSP 2025](https://github.com/deezer/skey/tree/80d9590e150b836a341dfc6dbf05aa20bc81d10b) on the same files as a descriptive comparison. Use the upstream key mapping, peak normalization, resampling, variable-Q and model, Python SoundFile for decoding, CPU PyTorch 2.10.0 and nnAudio 0.3.3. Checkpoint SHA-256 `78dfd0ad4fa9434bf7cec70a25934b7c575bda9c80e994700140770ad3a5ead4`. Noncommercial research only. No weights, predictions as training targets or new runtime dependencies enter the product. [KeyMyna](https://github.com/echo-cipher/KeyMyna) needs its embedding and checkpoint pipeline. The [MusicFM submission](https://huggingface.co/jiangbing33/MusicFM_MLP_For_Music_Global_Key_Detection) reports a 1.3 GB checkpoint. Neither has a matched score here.

## Ruler and native checks

The detail panel projects the effective musical interpretation through Waveform Native’s exact fractional time origin and oriented transform. The same two edge hairlines run across the viewport even where there is no evidence. The canvas stays flat. A canvas-colored keyline extends 0.8 logical pixels around individual strokes and glyphs to preserve contrast on bright audio. Cue flags and the playhead paint above the ruler.

Use powers of two counted from bar one or the chosen reference. These are display intervals only. Estimate one local bar from up to a bar on either side. Multiply its width by the boundary’s group size and cap the result at the supported section extent except at the chosen reference. Omit crowded marks and numbers entirely. All distances below use logical pixels.

- At 40 pixels of group spacing, draw paired 9-pixel edge marks. At 112, lengthen them to 14 and admit a number if its measured length plus 12 fits. Hide the lower priority number if the gap falls below 4.
- Only a major mark with at least 64 pixels per individual bar crosses the waveform. At close zoom every bar qualifies.
- Beats, halves and quarters require at least 20 pixels per respective interval. Their paired marks are 9, 6 and 3 pixels deep. Short panels reduce mark depth.

The Windows target measures and keeps ten 11-pixel semibold digit layouts and a minus sign. Use tabular digit advances, a separate minus advance and a 1.5 logical pixel gap on the forward side. Raise the shared baseline by one logical pixel inside the original cells, limited by the space above the ink after reserving the keyline and one device pixel for the boundary. Keep the same adjustment on all axes. Project a measured label reach for clipped text and one more for collisions. Higher musical rank wins, then the earlier boundary. Draw at the original position without text snapping. Only the surface clips partial glyphs. No label clocks or persistent visibility state are involved.

Use the first and last metered sections at the outer edges of the displayed audio range. A Track view can end inside a physical recording. When a contiguous queue run is visible its outer bounds govern the guides. Full-program views require the corresponding program endpoint too. Never project across a missing chapter, internal gap or file change. An exterior interpolation knot can continue the guide outside a clipped interval. Only supported in-range knots remain navigable.

Freeze the local period at the outer knot. Steady sections require four to eight intervals. Changing sections require eight. Check phase residuals against 2.5% of a pulse. At most two outer observations can deviate by up to one eighth of a pulse if the next eight intervals qualify. Reject an edge with four or more conflicting candidate events more than one eighth of a pulse out of phase. Use authored timing independently. Limit the distance to the audio edge to 32 bars for steady material and eight for changing material. Limit changing guides to sixteen bars from the knot.

A changing section can also start or finish with a short irregular partial bar. In that case test the nearest downbeat within the outer bar. Require at least four bars and 16 intervals with phase errors no greater than one sixteenth of a pulse. The outer knot must lie within one eighth of a whole pulse position, less than one bar from that downbeat. Keep the actual pickup untouched and omit colliding guide marks. Apply the same candidate conflict veto. The downbeat must be within 16 bars of the audio edge. Limit this guide to 32 bars. Keep the approved 67% contrast, signed quarter-beat offsets, reference groups and spacing. Only the renderer sees these positions.

Use [the chapter journey](../tools/qualify_musical_chapters.py) with the optimized qualification executable, a metered fixture and a new output directory. It verifies neighboring beat and bar frames in both directions, Track scope, a second-chapter click while the first is paused, reference controls and a library-only reopen. [The single-recording journey](../tools/qualify_musical_grid.py) covers edit, undo, redo, restart and restore. Keep captures and recordings with the private review build.

### Accuracy and Trust regression cases

Use the original individual FLAC files from Thunderdome 2nd Gen Part 1 — Malice To Society, disc 1. Keep recordings, detector output and native captures private. These are inspection cases without a manually verified beat reference.

- **01 Far Beyond You** has 10,049,508 frames at 44.1 kHz. At a 14.69-second span near 226.68 seconds, real bar 32 ends the changing section at frame 9,965,718. The last two intervals are 17,288 and 12,348 frames. Eight preceding intervals average 15,633.375 frames. Verify continued ruler phase and the absence of new navigation targets.
- **05 Yeah**, DJ Rob vs Da Future feat. MC Joe, has 14,297,808 frames at 44.1 kHz. Inspect at 144 seconds at both 120 and 14.69 seconds of span. The current model reports 160 BPM and 781 events. Sections at 0.04–24.04, 24.41–160.54 and 161.30–168.06 seconds have no meter. The gap to 184.06 seconds is unsupported. Only the final section has four-pulse meter, with bar one at frame 8,150,237. At 120 seconds of span the early beats fall below the tick threshold. Zooming in should show unnumbered ticks. Check the conflicting candidates after 308.18 seconds separately. Compare pulse level, phase, meter recovery and section breaks with human annotation and djay Pro in the future Fixed/Flexible evaluation. Do not treat either display as ground truth.
- **13 Mutation**, Placid K, has 10,214,736 frames at 44.1 kHz. At a 34.04-second span around six seconds, inspect the vocal intro and negative counts before audio. The first knots at 554,778 and 579,180 precede the downbeat at 603,288. The next 16 intervals average 16,713.875 frames. Keep those two pickup knots unchanged. Compare the inferred phase with human annotation and a future flexible interpretation.
