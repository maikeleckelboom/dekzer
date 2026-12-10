# GPUI Base dock patch

Dekzer vendors the Apache-2.0 GPUI Base 0.13.0 crate. Its published archive has SHA-256 `32a77e3d0a9fd6527d9616a1ede22460a8e7f94b5ce3b4873aa2c7aa2c823856`. The application uses the upstream dock tree, panel serialization, resize handles, reorder and drop behavior.

| Capability | Ownership |
| --- | --- |
| General panel resizing | Upstream 0.13 handles visible neighbors, fixed panel sizes, hidden slot restoration, measured bounds and drag cancellation. General groups use the upstream solver and drag interaction. |
| Dock split sizing | The local dock skin supplies each panel's operating minimum. Dock slots express preferred sizes as shares, keeping their proportions as the viewport changes or a neighbor hits its minimum. A splitter press captures measured geometry and its initial preferences for gesture undo. |
| Side dock presentation | A container query supplies available width. The center yields to its operating minimum, then side docks yield in interaction order. Automatic folding retains saved preferences and moves focus out of a concealed panel. |
| Workspace capture and undo | The host can inspect measured layout without serializing panel content, replay a completed resize and observe folding independently of preference changes. |

The patch affects the dock area, side layout and resizable group. The Windows presentation and D3D11 texture bridge live in Waveform Native. The workspace pins both to one engine revision.
