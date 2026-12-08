//! Where this profile keeps its files on Windows.
use std::path::PathBuf;

/// The profile directory: `DEKZER_PROFILE_DIR`, or Dekzer's folder in local
/// application data.
pub fn directory() -> Option<PathBuf> {
    std::env::var_os("DEKZER_PROFILE_DIR")
        .map(PathBuf::from)
        .or_else(|| {
            // Tests can opt into a fixture profile. They must never use the
            // installed application's state or rebuildable cache by default.
            if cfg!(test) {
                return None;
            }
            std::env::var_os("LOCALAPPDATA").map(|p| PathBuf::from(p).join("Dekzer"))
        })
}

/// The library database of this profile.
pub fn library_database() -> Option<PathBuf> {
    directory().map(|p| library_core::store::Store::in_profile(&p))
}
