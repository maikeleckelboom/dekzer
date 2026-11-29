# Media Core correction handoff

Branch `integrate/media-core`, PR #49. The production baseline was `01d609dc` and the original PR qualification was `aee7a8e`. The corrected transport implementation is `9699f71`. Waveform Native and the Windows presentation patch retain their existing private pin.

The corrections bind preparation to its request, preserve explicit folder admission, retry incomplete metadata and distinguish catalog estimates from measured endpoints. Raw MPEG counts now agree before and after decoding. Origin reconstruction matched sequential AAC on the stress signal. Adjacent seeks cancel superseded work within their original FIFO ordering boundary.

The [independent qualification report](media-correction-qualification.md) includes the optimized comparison, both 45-case corpora, independent Linux tests, 270 default workspace tests, mixed-file metadata, six native open/drop/restart journeys, catalog and scrub results. One FFmpeg fixture-generation attempt failed and both focused repeats passed. Actual Explorer OLE drag initiation, physical audible latency and unqualified codec profiles remain outside the evidence.

The [principal PR](https://github.com/maikeleckelboom/disqro/pull/49) carries final revision and tree provenance, the production digest and the hosted job results. The next action is owner review for merge authorization.
