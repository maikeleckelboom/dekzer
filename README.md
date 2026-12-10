<h1><picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/brand/dekzer-lockup-white.svg">
  <img src="assets/brand/dekzer-lockup-black.svg" alt="Dekzer" width="240">
</picture></h1>

Dekzer is a native Windows music player for local collections. Open an album and listen from beginning to end, even when every track lives in one continuous recording. Open a second browser, pull a waveform alongside the queue, or make room for a spectrum. The music keeps playing as the workspace changes.

![Dekzer playing a chapter from a CUE program with its queue, waveform, spectrogram and stereo field visible](docs/images/listening-workspace.png)

## In the player

- **From files to releases.** Play a folder, a file or a CUE sheet directly. Register a collection to browse its artists, discs and releases as ingestion progresses. Files keeps the physical hierarchy. Library follows the music.
- **An album in order.** Keep authored CUE intervals, multi-disc order and the playback scope you chose. A playlist can hold individual chapters alongside whole-file Tracks. Favorites, ratings and listening history stay on your machine.
- **A workspace that remembers.** Arrange independent browsers, queues and instruments in tabs and nested splits. Sidebars fold when space gets tight. Return to the wider window and your preferred layout comes back.
- **A closer look at the sound.** Follow the whole program or zoom into the playing Track. Detailed waveforms, a live spectrum, a spectrogram and a stereo field share the playback clock.

## Run on Windows

Dekzer is in private development. Building from source requires Windows x64, the MSVC build tools, Rustup and read access to Waveform Native. From the repository root, build and launch the optimized player.

```powershell
.\build.ps1 -Release
.\target\release\dekzer.exe
```

Open a folder with **Ctrl+O**. Use **Ctrl+K** for library search and **Ctrl+F** to filter the active browser. [Listening guide](docs/listening.md) · [Supported media](docs/media-compatibility.md) · [Development builds](docs/development-builds.md)

## Architecture

The interface composes independent Rust engines for cataloging, playback and analysis. Media Core supplies verified audio to all three. Persistent analysis runs off the playback path. Waveform Native draws on the same Direct3D device as GPUI.

![The Dekzer shell and its catalog, playback, analysis and media boundaries](docs/images/architecture.svg)

[Crate and feature graphs](docs/engineering/architecture.md) · [Catalog relationships](docs/engineering/catalog.md) · [Engineering contracts](docs/engineering/README.md)

Collection Intelligence & Search is next. The longer path leads from a more adaptive player to independently playable decks and a deeper understanding of rhythm and musical structure. [Product roadmap](docs/engineering/roadmap.md)
