//! Dekzer's library, without an interface: Tracks and folder reading, the
//! library store with its index and worker, the rebuildable cache, CUE
//! programs and listening history. SQLite is private to this crate.
pub mod cache;
pub mod cue;
pub mod discovery;
pub mod identities;
pub mod library;
pub mod listening;
pub mod ordered_result;
pub mod playback_reader;
pub mod schema;
pub mod store;
#[cfg(any(test, feature = "test-support"))]
pub mod testing;
pub mod timeline;
