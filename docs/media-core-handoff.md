# Media Core mission

Branch `integrate/media-core`, based on verified production main `01d609dc`. Waveform Native and its GPUI patch both resolve to `c0c765e4`. This worktree has independent build outputs and reuses local Cargo intermediates.

The production reader accepts a known length, one audio stream and up to two channels. It applies MP4 edits based on codec identity and reopens the path for edits. Its packet API allocates Kira frames for both playback and waveform analysis. Discovery admits eight extensions. The Format column derives from the filename. Persistent logical track identities and the personal library schema are outside the decoder boundary.

The core, product integration and generated compatibility runner are implemented. The Windows reference corpus passed all 45 cases. The independently built Linux package passed the original 44-case corpus, its three API tests, and focused positive/negative WavPack checks after checksum enforcement. The final Windows workspace suite passed 258 product and three core contract tests. Warnings-denied workspace Clippy passed.

The first native MP4 run selected the file but lost it during a second folder scan. The activation worker now carries the explicit file through its own projection. Its focused test and all five independent native opens passed. The final shutdown receipts name each requested asset and show more than three seconds of rendered transport. The private waveform scrub journey also passed.

The final 40,960-row native catalog journey and the 100,089-track synthetic scan passed. The two optimized waveform workloads produced identical geometry and cache sizes on main and the mission branch. Release grew by 482,816 bytes. The normal and stress AAC seek errors, additional probe/metadata cost and unqualified profiles are recorded in the [qualification report](media-qualification.md).

Implementation revision `ddaf29e`. The principal integration PR carries the final reviewed commit, tree, artifact digest and hosted status. The next action is independent review of that PR. Integration and release require owner approval.
