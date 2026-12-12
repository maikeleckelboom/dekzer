//! A bounded index of live verified leases. Only callers own file handles.
use super::{VerifiedFile, digest, object::windows_file_id};
use std::{
    collections::VecDeque,
    fs::File,
    io,
    os::windows::io::AsRawHandle,
    sync::{Arc, Mutex, Weak},
};
use windows::Win32::{
    Foundation::HANDLE,
    Storage::FileSystem::{GetFinalPathNameByHandleW, VOLUME_NAME_GUID},
};

pub(super) const CAPACITY: usize = 16;
static PINS: Mutex<VecDeque<(Arc<StreamKey>, Weak<VerifiedFile>)>> = Mutex::new(VecDeque::new());

#[derive(PartialEq)]
pub(super) struct StreamKey {
    path: Vec<u16>,
    volume: u64,
    id: [u8; 16],
}

impl StreamKey {
    pub(super) fn of(file: &File) -> Option<Self> {
        let (volume, id) = windows_file_id(file)?;
        if id == [0; 16] {
            return None;
        }
        let mut path = vec![0; 512];
        // SAFETY: the live file handle and sized output buffer outlive each call.
        let name = |path: &mut [u16]| unsafe {
            GetFinalPathNameByHandleW(HANDLE(file.as_raw_handle()), path, VOLUME_NAME_GUID) as usize
        };
        let mut len = name(&mut path);
        if len >= path.len() && len <= 32_768 {
            path.resize(len, 0);
            len = name(&mut path);
        }
        if len == 0 || len >= path.len() {
            return None;
        }
        path.truncate(len);
        Some(Self { path, volume, id })
    }

    fn unnamed(&self) -> bool {
        // A normalized volume-GUID path has no drive-letter colon.
        !self.path.contains(&u16::from(b':'))
    }
}

pub(super) fn verify(
    file: File,
    known_object: bool,
    audio_only: bool,
    alive: &dyn Fn() -> bool,
) -> io::Result<Arc<VerifiedFile>> {
    // The newly opened file already excludes writes and deletion. An upgrade
    // hands off the original hashing handle without any gap in protection.
    let stream = if known_object {
        StreamKey::of(&file).map(Arc::new)
    } else {
        None
    };
    let reusable = stream.as_ref().filter(|key| key.unnamed());
    if let Some(key) = reusable {
        let pin = PINS
            .lock()
            .unwrap()
            .iter()
            .find(|(k, _)| k == key)
            .and_then(|(_, weak)| weak.upgrade());
        if let Some(pin) = pin
            && (audio_only || pin.revision.is_some())
        {
            #[cfg(test)]
            super::reuse_tests::hit();
            return Ok(pin);
        }
    }

    // Only a positively identified, pinned stream can be reopened
    // without the raw digest. Other leases keep full verification.
    let (revision, audio) = digest::revisions(&file, audio_only && reusable.is_some(), alive)?;
    let pin = Arc::new(VerifiedFile {
        file,
        revision,
        audio,
        stream: stream.clone(),
    });
    if let Some(key) = reusable {
        let mut pins = PINS.lock().unwrap();
        // Do not downgrade a full verification that won a concurrent race.
        if pin.revision.is_none()
            && let Some(full) = pins
                .iter()
                .find(|(k, _)| k == key)
                .and_then(|(_, weak)| weak.upgrade())
                .filter(|p| p.revision.is_some())
        {
            return Ok(full);
        }
        pins.retain(|(k, weak)| k != key && weak.strong_count() > 0);
        if pins.len() == CAPACITY {
            pins.pop_front();
        }
        pins.push_back((key.clone(), Arc::downgrade(&pin)));
    }
    Ok(pin)
}
