# Musical evaluation and dependencies

This is the original grid3 evaluation. Keep it as a historical baseline. The [grid4 comparison](musical-refinement.md) uses additional recordings, new operational metrics and separate research references.

This is a small, frozen, local benchmark for [musical intelligence](musical-intelligence.md). The strongest application is inspecting regular electronic material. Check downbeats, slow tempos and key by ear. A detector can be confidently wrong about all three.

## What was measured

[Partitions and checksums](evidence/musical-intelligence/partitions.csv) were fixed before selection. Development, validation and test contain 60/30/60 excerpts each for tempo and key plus 5/4/8 full recordings and three generated rhythms per split. Evaluate the held-out split once after selection. No model was trained here.

- [GiantSteps tempo](https://github.com/GiantSteps/giantsteps-tempo-dataset/tree/d51ab2422e76abacfaa86616a57054bc222ec9fd) v2 primary crowd label, with alternate votes and old labels for sensitivity. One zero development label excluded. [GiantSteps key](https://github.com/GiantSteps/giantsteps-key-dataset/tree/6bcd492c825ac9b8597bc650a5f6fd18b6c43d2b) with [GiantSteps+](https://zenodo.org/records/4153506) revised global major/minor, confidence 2 for primary scores. See Ángel Faraldo, [Tonality Estimation in Electronic Dance Music](https://doi.org/10.5281/zenodo.1101082), UPF, 2017. Research excerpts from the [JKU archive](https://www.cp.jku.at/datasets/giantsteps/backup/), verified by published MD5.
- Sort each corpus by SHA-256 of `dk137-v1:` plus checksum filename stem. Keep key first, then tempo. Reject repeated IDs or MD5s and repeated normalized artists or titles where the revised key sheet permits. Take the first 150 per task. Assign accepted entries cyclically to development, development, validation, test, test. Related masters, remixes and training overlap can remain.
- [RWC Genre](https://zenodo.org/records/18656623) with [preprocessed beats](https://github.com/rwc-music/rwc-annotations/tree/0a1a6c31dbe73a7f5d44f7caef8cd0999402a4c2), first pulse marks downbeats. Hand-selected styles, original full duration. Excluded RWC Pop because of teacher exposure. Audio for offline noncommercial evaluation only. No private music, reference labels or research audio in Git.
- FFmpeg decoded mono f32 at 22,050 Hz for all algorithm comparisons. Media Core stereo and native-rate resampling are separate integration checks. Python used NumPy, SciPy, librosa 0.11 and mir_eval 0.8.2. No initial trim. Compute one-to-one maximum event matches separately at each tolerance and macro-average per recording. At 70 ms, measure signed estimate minus reference in ms, mean absolute error, median and p95 absolute error, last matched decile median and its change from the first decile. Timing is conditional on matching. Misses include unsupported regions. Extras include duplicate predictions. Use mir_eval default continuity and unidirectional fifth scoring. Recomputed precision at 50 ms separately after finding an early report had reused its field for median error.
- Before selection the exploratory floors were 70% tempo within 4%, 50% exact and 0.62 weighted key, 0.95 beat F1 at 20 ms on regular synthetic percussion, 0.75 beat and 0.50 downbeat F1 at 70 ms on regular full drum recordings. The drum metadata was empty in the extracted subset. That stratum remains unverified. Report all full recordings and house/techno separately. Investigate p95 and end error within 20 ms on steady material. Aim for under 0.1 wall seconds per audio second and under 128 MiB scratch on one lane. These are exploratory targets.

## Results

| Split | Tempo within 1% / 4% | Key exact / weighted / coverage | Beat F1 at 20 / 70 ms | Downbeat F1 at 70 ms |
| --- | --- | --- | --- | --- |
| Development | .831 / .898 | .622 / .727 / .978 | .694 / .846 | .365 |
| Validation | .900 / .933 | .609 / .639 / .739 | .898 / .972 | .707 |
| Held out | .850 / .883 | .619 / .705 / .952 | .603 / .756 | .539 |

[Individual EDM results](evidence/musical-intelligence/held-out.csv) include coverage and error classes. On 60 tempo excerpts, 53 matched at 4%, 51 at 1%. No half-time, four double-time, one abstention and two other errors. Relative error over estimates averaged 8.21% absolute and +7.79% signed. Accepting any crowd alternative raises agreement to 95%. Using original labels gives 80%. Only 1/6 at or below 100 BPM matched, with four double-time errors. At >100–140 BPM 29/31 matched, >140–170 BPM 13/13, above 170 BPM 10/10 within 1%. No 190+ reference in that last group. All 14 drum and bass, eight techno and six trance examples passed at 4%. Both DJ tools failed. On item 1950701 the 87 BPM label conflicts with the estimated 173.98. Faster is not always right.

Of 42 high-confidence tonal references, 26 exact, five ascending fifths, three relatives, one parallel, five other errors and two abstentions. Weighted credits were 1, .5, .3, .2, 0 and 0 respectively. Tonic accuracy .643, mode .833. The chroma baseline reached .548 exact and .636 weighted. Against original keys the candidate reached .476 exact. Including weaker revised labels gives .632 exact across 57 tonal references. Withholding margins below .100 gave 16/21 exact, below .150 gave 8/11. This is not a calibrated probability or a guarantee of compatible transitions.

| Held-out method | Tempo within 4% | Beat F1 at 20 / 70 ms | Downbeat F1 at 70 ms | CMLt / AMLt | Mean absolute / p95 ms |
| --- | --- | --- | --- | --- | --- |
| librosa onset and dynamic programming | .317 | .094 / .613 | — | .528 / .791 | 38.83 / 61.45 |
| Upstream fixed grid | .900 | .526 / .699 | .498 | .706 / .812 | 18.55 / 43.77 |
| Upstream raw peaks | .867 | .629 / .783 | .684 | .652 / .714 | 16.68 / 40.63 |
| Tiled operational grid | .883 | .603 / .756 | .539 | .623 / .705 | 15.83 / 38.54 |

Raw peaks use the same upstream student on the full recording, SciPy peak height .5/.3 and distance 10/35 frames for beat/downbeat. Raw tempo uses the median interval. The fixed grid repeats the upstream fitted period and downbeat every four pulses. The production comparison changes context and postprocessing together. It trades some event recall and bar accuracy for bounded PCM, editable stable and changing sections, gap semantics and reduced matched error. Raw detections remain available. On validation an extra phase-conflict veto reduced downbeat F1 from .707 to .575 and did not improve development. A harmonic-novelty phase experiment also failed to justify a new rule. A swept kick elicited false keys before requiring concurrent narrow peaks. The key baseline uses mean 8,192-point librosa chroma and unmodified Krumhansl–Kessler correlation.

[Full results by recording](evidence/musical-intelligence/full-recordings.csv) include precision, recall and F1 at 20/50/70 ms. A leading d means downbeat. Steady is the fraction of inferred beats in steady sections. Meter compares rounded median bar/beat interval ratios. Phase requires both downbeat precision and recall at least .5 at 70 ms. They are coarse proxies. Across eight held-out pieces meter matched 6/8 and phase 4/8. Beat F1 at 50 ms was .736, downbeat .521. CMLc was .505 and AMLc .545. At 70 ms 1,479 of 4,071 beats were missed with 465 extras. Downbeats had 658 misses among 1,071 and 74 extras. Mean signed error +3.21 ms, average median absolute error 13.47 ms, absolute end error 7.71 ms and absolute drift 12.05 ms. A favorable end score can hide an unsupported tail.


The house/techno pair scored .937 beat and .923 downbeat F1 at 70 ms. G018 house met the tight target with p95 15.19 ms and last-decile median +7.39 ms. G021 techno missed with p95 39.06 ms and +36.01 ms drift despite .905 F1 at 70 ms. G022 funk had .973 beat F1 and zero downbeat F1. G010 metal reached only .281 beat F1 despite many steady estimates. Development jazz had 758 missed beats. Steadiness alone cannot certify musical correctness. Eight songs cannot establish population reliability.

Generated 60-second rhythms start at 370 ms. Accented, exponentially decaying swept kicks with seeded attack noise use a saturating nonlinearity above 160 BPM. Development used 120/190/142, validation 90/177/205, held out 127.5/196/111. The 142 and 111 schedules use three pulses. Held-out beat F1 at 20 ms was .999, downbeat F1 at 70 ms .993, p95 2.50 ms. At 190 BPM the corresponding beat F1 was .976, p95 1.70 ms and end offset −1.69 ms. In extra stress schedules, a 90–190 ramp gave .968 at 20 ms, an abrupt 120–178 change gave 1.0, and a 25-second dropout separated two runs. Silence, noise, a lone tone and synthesized speech did not produce tempos. Generated C major at +27 cents and A minor at −21 cents resolved correctly.

Eighteen private hardcore examples were stress probes. A separate broadband flux pulse estimate can disagree about phase, subdivisions or even whether a beat exists. On sample 17 it suggested 179.76 BPM versus 179.98, 20 ms agreement F1 .779, matched p95 7.35 ms. Samples 0 and 13 had estimates of 189.87 and 210.01 but agreement only .191 and .362. No human beat reference was available for these masters. Their results cannot establish real 190 BPM accuracy.

## Candidate decisions

| Candidate | Decision |
| --- | --- |
| [Classical onset and dynamic programming](https://librosa.org/doc/main/generated/librosa.beat.beat_track.html) | Global periodicity from onset autocorrelation and a path penalty make a useful baseline. It has no separate bar evidence and missed too many pulse levels here. |
| [Beat This!](https://github.com/CPJKU/beat_this) and [Live](https://github.com/CPJKU/beat_this_live) | Independent beat and bar outputs are valuable. The offline teacher requires a different runtime or conversion. Causal prediction solves a different latency problem. |
| [Beat Transformer](https://arxiv.org/abs/2209.07140) and [BeatFM](https://ieeexplore.ieee.org/document/11209446/) | Demixed attention and pretraining are research leads. Separation cost, model conversion and checkpoint rights would need qualification. No measured head-to-head claim. |
| [madmom](https://github.com/CPJKU/madmom/blob/main/LICENSE) and [Essentia](https://essentia.upf.edu/licensing_information.html) | Useful comparisons for temporal decoding and tuning-aware pitch profiles. The former separates BSD code from restricted model data. The latter requires an AGPL or commercial deployment decision and separate model review. |
| [libKeyFinder](https://github.com/mixxxdj/libkeyfinder) and [S-KEY](https://github.com/deezer/skey) | GPLv3 native integration and research-only pretrained weights respectively would introduce unapproved distribution commitments. S-KEY's code license alone does not clear weights. |
| [tract](https://github.com/sonos/tract) and [ONNX Runtime](https://onnxruntime.ai/docs/performance/tune-performance/threading.html) | Portable graph execution or optimized providers remain possibilities. The selected student already has a CPU implementation. Conversion, numerical equivalence, runtime packaging and thread pool management would add risk without measured benefit here. |
| [beatgrid](https://github.com/tha23rd/beatgrid/tree/ae25ffbdab6539fcdfafe74ed83865721c857cc1) | Adapt the Rust network and use its fixed fit as a baseline. The general-purpose decoder, internal parallelism, full-file buffers and fixed meter are unsuitable for this host. One network and two specialized spectral resolutions fit the deployment budget. |

### Offline inventory

[Student v4 model card](https://github.com/tha23rd/beatgrid/blob/ae25ffbdab6539fcdfafe74ed83865721c857cc1/docs/model.md) describes 529,154 float32 parameters, Beat This! final0 distillation on 1,813 dance tracks and additional modified expert targets on 1,001 matches. The packaged safetensors image is 2,122,520 bytes. SHA-256 is `5c8efab942fea1c196207a9b7ab32618f01568fe2a757a93c5dd94c60d429167`. Both code and weights are offered under MIT or Apache-2.0. Use MIT with the included [license](../crates/musical_intelligence/models/LICENSE-MIT) and [notices](../crates/musical_intelligence/models/NOTICE). Preserve teacher MIT and modified Raveform label CC BY 4.0 attribution in distribution. The upstream grant does not establish clearance of every training recording. Revisit provenance before public release.

The weight image is a required build input. No download, search path, Python or fallback model. The first tile verifies digest and tensor layout before sharing a read-only instance. An invalid image fails analysis. Keep the notices with the executable, also available via `dekzer-cli analysis music-notices`. Direct numerical dependencies are realfft 3.5.1 (MIT), rubato 5.0.1 and matrixmultiply 0.3.11 (MIT or Apache-2.0), safetensors 0.8.0 (Apache-2.0), plus workspace serde, anyhow and SHA-256. Respect dependency licenses and applicable notices when packaging. Review the locked normal dependency graph with `cargo tree --locked -p musical-intelligence -e normal`. No parallel matrix kernel feature. Same-build chunking and ordering are deterministic on the tested host. Floating kernels across CPUs, compiler versions and future backends need parity checks before sharing producer identities.

## Throughput

Windows x64, Ryzen 7 8845HS, eight physical cores and sixteen logical processors, about 31 GiB RAM, SSD, no GPU inference. Production CLI, ten independent registered recordings totaling 1,883.27 s. New processes and fresh analysis journals, warm source files. Measure request execution through publication and shutdown, excluding initial catalog indexing and submit. Two sweeps in reverse order, both missions quiet, sampled compiler and linker count zero. The machine was not otherwise isolated.

| Profile | Lanes | Seconds | Mean CPU seconds | Peak working set MiB | Tracks/min |
| --- | --- | --- | --- | --- | --- |
| Quiet | 1 | 14.10, 14.06 | 13.67 | 45–46 | 42.6 |
| Balanced | 4 | 4.97, 4.98 | 15.66 | 130–132 | 120.7 |
| Maximum Performance | 7 | 3.61, 3.57 | 16.20 | 203–221 | 167.0 |

The same ten payload digests were produced on all six runs. Quiet used 0.0075 wall seconds per audio second. Maximum yielded 3.92× throughput for 1.18× CPU time and substantially more memory. Two runs do not establish tail latency. These figures apply to the CLI before the final presentation-only header adjustment. They do not measure disk-cold reads, foreground contention or an audio device.


### Instrumentation and parity

In an independent timing build the adapted network produced identical beat and downbeat arrays to the upstream Rust implementation for matched full-context 4, 21 and 59 second inputs (4,203 frames per head). This compares equivalent input features and convolution code paths on this CPU. It does not imply parity between tiled and unlimited context or with the original PyTorch teacher.

A 160-second, 44.1 kHz stereo input in that harness took 1.30 seconds. Feed and mix accounted for 33 ms, lazy initialization 4.5 ms, resampling 70 ms, attack extraction 3.8 ms, pitch features 68 ms, log-mel 130 ms, inference 989 ms, grid interpretation 0.4 ms, projection 0.5 ms and serialization 0.1 ms. The second pass took 1.31 seconds with the model resident. This excludes media decoding. Other compilation was active, so use these numbers to locate costs only.

The optimized qualification adapter published 30 Track products totaling 1,061,838 bytes on 11 physical recordings, including 20 CUE intervals in a single 77-minute source. The first parallel prototype repeated the full pass when chapter batches changed lanes. A shared, source-keyed handoff reduced it to 11 passes total. In that run cumulative worker seconds were .80 admission, 1.59 verification, .005 open, 6.96 decode, 46.41 extraction, .005 encoding and .31 publication. Concurrent stages and workers overlap. Do not sum those figures as wall time.

Use `cargo test --locked -p musical-intelligence`, `cargo test --locked -p analysis-core --test lifecycle` and the isolated Windows journey `python -B tools/qualify_musical_grid.py <qualification-exe> <metered-track> <new-output-folder>`. The last command registers the entire containing folder in a disposable profile. Select a prepared fixture with a metered intro and use a private evidence directory. Keep source material and captures local.
