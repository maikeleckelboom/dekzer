# GPUI Base dock patch

Dekzer vendors the Apache-2.0 GPUI Base 0.13.0 crate. Its published archive has SHA-256 `32a77e3d0a9fd6527d9616a1ede22460a8e7f94b5ce3b4873aa2c7aa2c823856`. The application uses the upstream dock tree, panel serialization, resize handles, reorder and drop behavior.

| Capability | Ownership |
| --- | --- |
| General panel resizing | Upstream 0.13 handles visible neighbors, fixed panel sizes, hidden slot restoration, measured bounds and drag cancellation. General groups use the upstream solver and drag interaction. |
| Dock split sizing | The Dekzer dock skin supplies each panel's operating minimum. Dock slots express preferred sizes as shares, keeping their proportions as the viewport changes or a neighbor hits its minimum. A splitter press captures measured geometry and its initial preferences for gesture undo. Both plain groups and dock splits use the upstream neighbor-transfer algorithm. |
| Side dock presentation | Dekzer’s skin allocates sidebar widths using panel minima, the center’s comfortable width and the last side touched. One generic renderer hook supplies the result to drawing and drag limits. The toolkit keeps gesture state and saved preferences and reports when a focused panel folds. |
| Workspace capture and undo | The host can inspect measured layout without serializing panel content, replay a completed resize and observe folding independently of preference changes. |

The patch affects the dock area, side layout and resizable group. The Windows presentation and D3D11 texture bridge live in Waveform Native. The workspace pins both to one engine revision.

## Limits of the published API

The stock renderer can style a split frame and a resize handle. Its dock tree constructs the actual resizable slots internally with a default minimum. A panel cannot propagate its operating dimensions into the parent and sibling constraints through these hooks. Setting a minimum on a child leaves the parent splitter free to allocate less space. The open-state API also persists an explicit close, so using it to implement temporary folding would overwrite user intent.

The upstream tree and size setters already support reordering, explicit restoration and undo replay. The remaining generic extension points suitable for an upstream proposal are recursive panel minima, preferred split weights separate from measured bounds, a sidebar allocation hook, and completed resize events carrying press and release preferences. Dekzer owns the workspace policy, history and panel dimensions in its shell.
