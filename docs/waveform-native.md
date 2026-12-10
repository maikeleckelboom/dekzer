# Waveform Native

Dekzer owns playback, source verification, the catalog and durable evidence. Waveform Native owns multiresolution waveform analysis, projection and D3D11 rendering. A host gives a view a verified source, an interval and the shared playback clock. Several views can use the same evidence with different zoom, orientation and follow settings.

Retained textures live on the device that owns the GPUI window. New audio, geometry, scene or device state invalidates the appropriate work. Hidden decks release targets and stop scheduling frames. A recreated device rebuilds its resources from retained evidence. Qualification checks retained motion, texture recovery and the frame budget with the real Windows compositor.

## Dependency and presentation contract

GPUI Kit and Base are 0.13.0. Dekzer selects the Fast backend, with Fast, Windows and D3D11 at 0.1.22 and windows-rs at 0.62.2. The Windows platform crate and its sibling renderer come from the same Git revision as Waveform Native. Keep only one resolved copy of each. The executable supplies the Windows application manifest with PerMonitorV2 and Common Controls v6.

- **Upstream** owns session attachment, headless operation, device monitoring, idle wake and the software partial redraw path. Dynamic texture refresh invalidates the scene after a write.
- **The engine bridge** lends the window’s own D3D11 device and registers render-target textures for composition. The retained-present request marks a frame before callback dispatch. GPU buffer reuse, host timing and recovery diagnostics live with their resource owners.
- **Dekzer** owns workspace policy, presentation settings, and binding the correct playback occurrence and source revision to each panel.

The application’s dock extensions are recorded separately. CI grants engine access through the protected trusted job. [Dock patch inventory](../vendor/README.md) · [Engine patch provenance](https://github.com/maikeleckelboom/waveform-native/blob/018b5f0253e9cae2c628e7b4b2df0da0f5bf99d7/docs/gpui-platform.md) · [Windows build workflow](development-builds.md)
