# Media compatibility

The table describes generated assets that were decoded through EOF and compared with FFmpeg. Each positive case also compares six source-frame windows, including both ends, against uninterrupted decoding. Unless stated otherwise the input is a two-second, two-channel, 48 kHz signal. Native application evidence is recorded separately in the qualification report. An extension admits a candidate to a folder scan. Actual decoding is selected from the file contents.

| Container and filename | Qualified audio | Timing, layout and limits |
| --- | --- | --- |
| MPEG audio · MP1, MP2, MP3 | MPEG-1 Layer I synthesized subbands, Layer II, Layer III LAME with trim metadata, VBR MP3 without Xing | Raw Layer II and headerless MP3 retain coded frames. The tagged MP3 returned 96,000 frames. The headerless VBR file returned all 97,920 reference frames. |
| FLAC · FLAC, Ogg FLAC · OGA | Native mono 44.1 kHz and stereo 48 kHz, Ogg-mapped stereo | Exact reference and seeks. Native FLAC text and embedded front-cover extraction are separately exercised. |
| RIFF WAVE · WAV, WAVE, BWF | Integer PCM, f32, f64, 24-bit Broadcast Wave, stereo MS ADPCM and IMA ADPCM | 96 kHz positioned 5.1 and 192 kHz f64 are included. BWF audio is decoded without interpreting time-reference or loudness fields. MS ADPCM matched exactly. IMA rounding differed by at most 0.001465 normalized amplitude. Both ADPCM seek windows reproduced their sequential output. |
| RF64, BW64, Sony Wave64 | 24-bit stereo PCM in all three containers | Exact samples and seeks. A sparse RF64 containing over 4 GiB of PCM has a separately verified last sample. Extended-size ancillary tables and different valid/stored bit depths are rejected. ADM object rendering is outside this reader. |
| AIFF, AIFF-C · AIF, AIFF, AIFC | Big-endian 24-bit PCM and little-endian `sowt` PCM | Exact reference and seeks. Other AIFF-C compression types are unqualified. |
| AAC · ADTS, AAC | AAC-LC | Coded length 97,280 frames. Full reference difference below 0.000001. Largest normal ADTS fixture fast-seek difference 0.005762. HE-AAC, xHE-AAC, USAC and protected audio are unqualified. |
| ISO BMFF · M4A, M4B, MP4 and MOV | ALAC in M4A, AAC-LC in M4B, AAC-LC in QuickTime MOV and MP4 with MPEG-4 video | 96,000 presented frames after the AAC edit. AAC seek difference up to 0.004272 on the normal fixture and 0.147037 on the separate stress signal. Two ALAC tracks with different rates, channel counts and lengths are individually qualified. A QuickTime ALAC sample entry produced by FFmpeg is explicitly rejected. |
| Ogg · OGG, OPUS | Vorbis and Opus mapping family 0 | Stereo Vorbis seek windows match sequential samples. Opus uses header gain and pre-skip. FFmpeg reference difference below 0.000031. Surround Opus mappings, chained logical programs and nonzero-gain variants are unqualified. |
| Core Audio Format · CAF | Stereo ALAC and big-endian 16-bit PCM | Exact samples and seeks on both fixtures. |
| Matroska · MKA, MKV | FLAC | Absolute FLAC coordinates avoid millisecond seek rounding. Other Matroska codecs require a qualified timeline. |
| WebM or Matroska with Opus · WEBM, WEBA, MKA | Standalone Opus and video-bearing WebM with VP8 | 96,000 presented frames after pre-skip and terminal discard. Selected audio packet headers are indexed without video decoding. Reject lacing, changed codec state, unknown-sized clusters, discontinuities and nonterminal padding. The current index caps selected audio packets at one million. |
| Sun/NeXT · AU, SND | Signed 16-bit big-endian PCM | Exact samples and seeks. Additional AU PCM and companded encodings are implemented but lack their own reference fixture. |
| WavPack · WV | Lossless 16-bit stereo standalone blocks | Exact reference and seeks. Bounded blocks, sparse seek checkpoints and CRC verification. Hybrid/correction files, DSD, channel groups and unknown total length are unsupported. Float and extended-precision WavPack remain unqualified. |

An extensionless FLAC and the same content named `wrong.txt` have identical PCM. Video-only MP4, corrupt WavPack, a short Wave64 file and nonaudio data named MP3 have explicit rejection checks. Built-in codec features beyond the matrix do not establish a product capability.

Media Core owns provider selection and sample-frame timing. [Reader and provider qualification](https://github.com/maikeleckelboom/dekzer/blob/4c65a3e81af0a5d6e7cbd13431867c33e8f7e73c/docs/media-qualification.md)
