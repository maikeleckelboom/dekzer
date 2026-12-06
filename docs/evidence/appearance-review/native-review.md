# Appearance and workspace native review

These are full-resolution lossless captures from Dekzer on Windows 11 build 26300 at 144 DPI. Each journey used a disposable profile. Playback used a silent output endpoint so the analyzers received the recording at its original level.

| Porcelain during playback | Graphite during the same playback |
| --- | --- |
| [![Populated Waveform, Spectrogram and Stereo Field in Porcelain](analyzers-porcelain.webp)](analyzers-porcelain.webp) | [![Populated Waveform, Spectrogram and Stereo Field in Graphite](analyzers-graphite.webp)](analyzers-graphite.webp) |

| Surface | Native captures | What to inspect |
| --- | --- | --- |
| Appearance | [Graphite at 1440 px](appearance-graphite.webp) · [Porcelain at 720 px](appearance-porcelain.webp) · [Expanded options at 720 px](appearance-advanced.webp) | The three theme previews share one row. With large text, the navigation keeps its width and the preset actions wrap. Both themes were also exercised at 900 px and with all five material choices. |
| Playback | [Porcelain](analyzers-porcelain.webp) · [Graphite](analyzers-graphite.webp) · [Vertical Waveform](waveform-vertical.webp) | The waveform, scrolling spectrogram and stereo field show the same registered stereo source. The span glyph turns with the time axis. |
| Release browsing | [Wide release](release-wide.webp) · [Constrained release](release-constrained.webp) · [Panel menu](release-panel-menu.webp) | Dragging the sidebar divider changes the introduction and track rows. Returning the divider restores two columns. Checking Single column in the panel menu keeps the introduction above the tracks across restarts. |
| Track rows | [Scrollbar beside a selected track](release-scrollbar.webp) · [Artist beneath the title](stacked-artist.webp) | Selection ends one shared gap before the scrollbar. The duration stays aligned as the thumb appears. Clicking the space beside an artist selects the track. Clicking the credit opens the artist. |
| Header controls | [Pointer hover](header-hover.webp) · [Keyboard focus](header-focus.webp) | A center group with multiple tabs reveals Add Panel in the same slot for hover and focus. Enter opens its menu. Single-panel and sidebar headers keep their ordinary controls. Separate physical drags moved each browser into Queue and then moved the whole window by 32 × 16 physical pixels. |
| Sidebar | [First scan](collection-scan.webp) · [Insertion before drop](sidebar-insertion.webp) | The active collection uses its artwork tile for progress. The insertion line identifies the destination. The resulting order survived restart. |

### Playback control

The earlier blank captures used tracks whose PCM samples were all zero. The repeat started directly in Porcelain with a registered 90-second, 44.1 kHz stereo signal. Both channels had RMS amplitude above 0.116. During uninterrupted playback the operator switched to Graphite and back to Porcelain. All three views populated at each stage. The trace recorded 4,980 FFT pairs, 4,955 spectrogram columns and 2,823 GPU waveform draws. The profile retained one committed waveform artifact.

### Palette and native material

All 72 combinations of designed palette, tone, accent and contrast met 4.5:1 for primary, secondary and faint text on the five tested solid surfaces, including selected rows. The forced-solid journey preserved the requested material and displayed the fallback reason. Physical compositor samples changed over black and white backdrops with Transparent and matched with Solid.

### Scrollbar geometry at the reviewed revision

The later overlay scrollbar correction supersedes the gutter shown in these captures.

The wide and single-column release layouts kept identical row bounds and duration pixels as the thumb appeared and faded. This held in Compact, Standard and Comfortable at native 144 DPI and with the Windows 96 DPI compatibility surface. At each density the gutter measured 24 logical pixels. Dragging the thumb scrolled both the release and the ordinary Tracks table.

The raw frames, traces, profiles, workspace checks and integration rehearsal are under `C:/dev/dekzer-mission-evidence/appearance-review` in `acceptance-continuation` and `composition-review`. [Interface handoff](../../design-review-handoff.md#appearance-review)
