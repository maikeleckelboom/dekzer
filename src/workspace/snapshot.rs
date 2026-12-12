use crate::{
    browse::places::PlacesState,
    browse::table::Layouts,
    workspace::panels::{InstanceId, PanelRecord},
};
use audio_core::queue::SavedQueue;
use gpui_kit::component::dock::{DockAreaState, DockPlacement};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
};

/// How the close button behaves. The preference defaults to off,
/// so closing Dekzer quits it unless the listener asks otherwise.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WindowPrefs {
    pub close_to_tray: bool,
}

use crate::ui::theme::AppearancePrefs;

/// Workspace preferences and panel placement beyond the dock geometry.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct WorkspaceState {
    /// The destination for navigation from Library and Files.
    pub active: Option<InstanceId>,
    /// The most recently closed instance of each type, in closing order.
    pub closed: Vec<ClosedPanel>,
    /// The height of the player's overview waveform, apart from its
    /// controls, so the interface's density never changes it.
    pub overview_height: Option<f32>,
    /// What the listener last chose in each type's settings, by type key.
    /// New instances of the type start from it; each instance then keeps
    /// its own settings in the layout.
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub preferences: std::collections::BTreeMap<String, serde_json::Value>,
}

/// A closed panel: its saved state, and the panels it was grouped with, so
/// reopening it puts it back beside them.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ClosedPanel {
    pub key: String,
    pub record: PanelRecord,
    /// Where to restore the instance if none of its former neighbors remain.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub region: Option<DockPlacement>,
    #[serde(default)]
    pub beside: Vec<InstanceId>,
    /// Insert before this former neighbor if it is still open.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before: Option<InstanceId>,
}

#[derive(Serialize, Deserialize)]
#[serde(default)]
pub struct WorkspaceSnapshot {
    pub volume: f32,
    pub output: audio_core::OutputPolicy,
    pub show_full_program: bool,
    /// Whether the player shows a seek slider or the overview waveform.
    pub timeline: crate::playback::player::Timeline,
    /// The dock layout, with every panel instance's own state. A layout with
    /// another version is replaced by the default layout.
    pub layout: Option<DockAreaState>,
    pub workspace: WorkspaceState,
    /// The column layouts a new Music Browser starts with.
    pub table_layouts: Option<Layouts>,
    pub places: Option<PlacesState>,
    pub queue: Option<SavedQueue>,
    pub window: WindowPrefs,
    pub appearance: AppearancePrefs,
    /// The view settings a new Music Browser starts with, and the folders
    /// shown with their subfolders.
    pub collection: crate::browse::collection::ViewPrefs,
    /// Folders open in Files.
    pub expanded: Vec<String>,
}
impl Default for WorkspaceSnapshot {
    fn default() -> Self {
        Self {
            volume: 0.65,
            output: Default::default(),
            show_full_program: false,
            timeline: Default::default(),
            layout: None,
            workspace: WorkspaceState::default(),
            table_layouts: None,
            places: None,
            queue: None,
            window: WindowPrefs::default(),
            appearance: AppearancePrefs::default(),
            collection: Default::default(),
            expanded: Vec::new(),
        }
    }
}
pub fn location() -> Option<PathBuf> {
    crate::platform::profile::directory().map(|p| p.join("workspace-v1.json"))
}

/// Preserve an unreadable snapshot before starting a fresh workspace.
pub fn restore(p: &Path) -> anyhow::Result<(WorkspaceSnapshot, Option<String>)> {
    match fs::read(p) {
        Ok(bytes) => match (|| -> anyhow::Result<WorkspaceSnapshot> {
            let snapshot: WorkspaceSnapshot = serde_json::from_slice(&bytes)?;
            if let Some(saved) = &snapshot.queue {
                saved.queue.validate()?;
            }
            Ok(snapshot)
        })() {
            Ok(snapshot) => Ok((snapshot, None)),
            Err(error) => {
                let mut backup = tempfile::Builder::new()
                    .prefix("workspace-recovered-")
                    .suffix(".json")
                    .tempfile_in(p.parent().unwrap_or(Path::new(".")))?;
                backup.write_all(&bytes)?;
                backup.as_file().sync_all()?;
                let (_, path) = backup.keep()?;
                Ok((
                    WorkspaceSnapshot::default(),
                    Some(format!(
                        "Opened a fresh workspace. The previous workspace was preserved at {} ({error}).",
                        path.display()
                    )),
                ))
            }
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            Ok((WorkspaceSnapshot::default(), None))
        }
        Err(e) => Err(e.into()),
    }
}
fn save(p: &Path, s: &WorkspaceSnapshot) -> anyhow::Result<()> {
    let bytes = serde_json::to_vec_pretty(s)?;
    if fs::metadata(p).is_ok_and(|m| m.is_file() && m.len() == bytes.len() as u64)
        && fs::read(p).is_ok_and(|saved| saved == bytes)
    {
        return Ok(());
    }
    let parent = p.parent().unwrap_or(Path::new("."));
    fs::create_dir_all(parent)?;
    let mut tmp = tempfile::NamedTempFile::new_in(parent)?;
    tmp.write_all(&bytes)?;
    tmp.as_file().sync_all()?;
    tmp.persist(p)?;
    Ok(())
}

/// Snapshot revisions are issued on the UI thread, before disk work is scheduled.
pub struct WorkspaceFile {
    path: PathBuf,
    committed: std::sync::Mutex<u64>,
    _lock: Option<fs::File>,
}
impl WorkspaceFile {
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            _lock: None,
            committed: Default::default(),
        }
    }
    /// Only one process may replace the primary workspace. A second window
    /// or failed restore gets a named recovery workspace of its own.
    pub fn open(path: PathBuf) -> (Self, WorkspaceSnapshot, Option<String>) {
        let open = || -> anyhow::Result<_> {
            fs::create_dir_all(path.parent().unwrap_or(Path::new(".")))?;
            let lock = fs::OpenOptions::new()
                .create(true)
                .truncate(false)
                .read(true)
                .write(true)
                .open(path.with_extension("lock"))?;
            lock.try_lock()?;
            let (snapshot, notice) = restore(&path)?;
            Ok((lock, snapshot, notice))
        };
        match open() {
            Ok((lock, snapshot, notice)) => {
                let mut file = Self::new(path);
                file._lock = Some(lock);
                (file, snapshot, notice)
            }
            Err(error) => {
                let other = path
                    .with_file_name(format!("workspace-session-{:016x}.json", fastrand::u64(..)));
                let notice = format!(
                    "Could not open the primary workspace ({error}). This session saves to {}.",
                    other.display()
                );
                (Self::new(other), WorkspaceSnapshot::default(), Some(notice))
            }
        }
    }
    pub fn commit(&self, revision: u64, snapshot: &WorkspaceSnapshot) -> anyhow::Result<()> {
        let mut committed = self.committed.lock().unwrap();
        if revision > *committed {
            save(&self.path, snapshot)?;
            *committed = revision;
        }
        Ok(())
    }
}

#[cfg(test)]
mod library_tests;
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn the_workspace_state_round_trips() {
        let closed = ClosedPanel {
            key: "dekzer.library".into(),
            record: PanelRecord {
                id: Some(InstanceId(9)),
                ..Default::default()
            },
            region: Some(DockPlacement::Right),
            beside: vec![InstanceId(4)],
            before: Some(InstanceId(4)),
        };
        let p = WorkspaceSnapshot {
            output: audio_core::OutputPolicy::Device {
                id: "fixture:endpoint-a".into(),
                name: "USB interface".into(),
            },
            workspace: WorkspaceState {
                active: Some(InstanceId(2)),
                closed: vec![closed.clone()],
                overview_height: Some(120.),
                preferences: [(
                    "dekzer.stereo-field".to_owned(),
                    serde_json::json!({"axes": "Polar"}),
                )]
                .into(),
            },
            expanded: vec!["c:/music".into()],
            ..Default::default()
        };
        let back: WorkspaceSnapshot =
            serde_json::from_value(serde_json::to_value(&p).unwrap()).unwrap();
        assert_eq!(back.workspace.active, Some(InstanceId(2)));
        assert_eq!(back.workspace.closed, vec![closed]);
        assert_eq!(back.workspace.overview_height, Some(120.));
        assert_eq!(back.workspace.preferences, p.workspace.preferences);
        assert_eq!(back.expanded, p.expanded);
        assert_eq!(back.output, p.output);
    }
    #[test]
    fn unknown_keys_are_ignored_and_not_written() {
        let p: WorkspaceSnapshot = serde_json::from_value(serde_json::json!({
            "volume": 0.4, "detailed_levels": true, "wave_layout": "compact",
            "show_levels": true, "show_full_program": true
        }))
        .unwrap();
        assert_eq!(p.volume, 0.4);
        assert_eq!(p.output, audio_core::OutputPolicy::SystemDefault);
        assert!(p.show_full_program);
        let saved = serde_json::to_value(&p).unwrap();
        for key in ["detailed_levels", "wave_layout", "show_levels"] {
            assert!(saved.get(key).is_none(), "{key}");
        }
    }
    #[test]
    fn the_player_timeline_defaults_to_the_slider_and_round_trips() {
        // Profiles from before the choice existed open with the slider.
        let earlier: WorkspaceSnapshot =
            serde_json::from_value(serde_json::json!({"volume": 0.4})).unwrap();
        assert_eq!(earlier.timeline, crate::playback::player::Timeline::Slider);
        let p = WorkspaceSnapshot {
            timeline: crate::playback::player::Timeline::Waveform,
            ..Default::default()
        };
        let saved = serde_json::to_value(&p).unwrap();
        assert_eq!(saved["timeline"], "waveform");
        let restored: WorkspaceSnapshot = serde_json::from_value(saved).unwrap();
        assert_eq!(
            restored.timeline,
            crate::playback::player::Timeline::Waveform
        );
    }
    #[test]
    fn late_snapshot_cannot_overwrite_shutdown() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("workspace.json");
        let file = WorkspaceFile::new(path.clone());
        let latest = WorkspaceSnapshot {
            volume: 0.25,
            ..Default::default()
        };
        file.commit(2, &latest).unwrap();
        file.commit(1, &WorkspaceSnapshot::default()).unwrap();
        assert_eq!(restore(&path).unwrap().0.volume, 0.25);
    }
    #[test]
    fn identical_snapshot_advances_revision_without_replacing_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("workspace.json");
        let file = WorkspaceFile::new(path.clone());
        let snapshot = WorkspaceSnapshot::default();
        file.commit(1, &snapshot).unwrap();
        let time = std::time::UNIX_EPOCH + std::time::Duration::from_secs(946684800);
        fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(time)
            .unwrap();
        file.commit(3, &snapshot).unwrap();
        file.commit(
            2,
            &WorkspaceSnapshot {
                volume: 0.1,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(fs::metadata(&path).unwrap().modified().unwrap(), time);
        fs::remove_file(&path).unwrap();
        file.commit(4, &snapshot).unwrap();
        assert_eq!(restore(&path).unwrap().0.volume, snapshot.volume);
    }
    #[test]
    fn corrupt_bytes_survive_recovery_and_subsequent_saves() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("workspace.json");
        fs::write(&path, b"truncated").unwrap();
        let (fresh, warning) = restore(&path).unwrap();
        assert!(warning.is_some());
        let backup = fs::read_dir(dir.path())
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .find(|p| p != &path)
            .unwrap();
        WorkspaceFile::new(path.clone()).commit(1, &fresh).unwrap();
        assert_eq!(fs::read(backup).unwrap(), b"truncated");
        assert!(restore(&path).unwrap().1.is_none());
    }
    #[test]
    fn concurrent_sessions_cannot_replace_each_others_workspace() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("workspace.json");
        let (first, _, _) = WorkspaceFile::open(path.clone());
        let (second, _, notice) = WorkspaceFile::open(path.clone());
        assert!(notice.is_some());
        second
            .commit(
                1,
                &WorkspaceSnapshot {
                    volume: 0.1,
                    ..Default::default()
                },
            )
            .unwrap();
        first
            .commit(
                1,
                &WorkspaceSnapshot {
                    volume: 0.2,
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(restore(&path).unwrap().0.volume, 0.2);
        assert_eq!(restore(&second.path).unwrap().0.volume, 0.1);
        drop(first);
        assert!(WorkspaceFile::open(path).2.is_none());
    }
    #[test]
    fn failed_replace_can_retry_same_revision() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("workspace.json");
        fs::create_dir(&path).unwrap();
        let file = WorkspaceFile::new(path.clone());
        assert!(file.commit(1, &WorkspaceSnapshot::default()).is_err());
        fs::remove_dir(path).unwrap();
        file.commit(1, &WorkspaceSnapshot::default()).unwrap();
    }
}
