//! Memoize a completed hash only when the pinned handle supplies qualified
//! journal evidence. Filesystems without a USN journal always hash.
use super::{AudioRevision, ContainerRevision, NativeFile, digest};
use std::{collections::VecDeque, fs::File, io, os::windows::io::AsRawHandle, sync::Mutex};
use windows::Win32::{
    Foundation::HANDLE,
    System::{
        IO::DeviceIoControl,
        Ioctl::{FSCTL_QUERY_USN_JOURNAL, FSCTL_READ_FILE_USN_DATA},
    },
};

#[derive(Clone, Copy, Eq, PartialEq)]
struct Version {
    object: NativeFile,
    epoch: u64,
    usn: i64,
    size: u64,
}
type Revisions = (ContainerRevision, AudioRevision);
static VERIFIED: Mutex<VecDeque<(Version, Revisions)>> = Mutex::new(VecDeque::new());

pub(super) fn revisions(
    file: &File,
    object: NativeFile,
    alive: &dyn Fn() -> bool,
) -> io::Result<Revisions> {
    let version = version(file, object);
    if let Some(key) = version
        && let Some(value) = VERIFIED
            .lock()
            .unwrap()
            .iter()
            .find(|(k, _)| *k == key)
            .map(|(_, v)| *v)
    {
        return Ok(value);
    }
    let result = digest::revisions(file, alive)?;
    if let Some(key) = version {
        let mut entries = VERIFIED.lock().unwrap();
        entries.push_front((key, result));
        entries.truncate(1024);
    }
    Ok(result)
}

fn version(file: &File, object: NativeFile) -> Option<Version> {
    let mut journal = [0; 128];
    let mut record = [0; 4096];
    let epoch = |b: &[u8]| (b.len() >= 56).then(|| u64::from_le_bytes(b[0..8].try_into().unwrap()));
    let before = epoch(control(file, FSCTL_QUERY_USN_JOURNAL, &mut journal)?)?;
    let bytes = control(file, FSCTL_READ_FILE_USN_DATA, &mut record)?;
    let after = epoch(control(file, FSCTL_QUERY_USN_JOURNAL, &mut journal)?)?;
    if before == 0 || before != after || bytes.len() < 60 || bytes[4..8] != [2, 0, 0, 0] {
        return None;
    }
    let size = u32::from_le_bytes(bytes[..4].try_into().ok()?) as usize;
    let reference = i64::from_le_bytes(bytes[8..16].try_into().ok()?);
    let usn = i64::from_le_bytes(bytes[24..32].try_into().ok()?);
    if !(60..=bytes.len()).contains(&size) || reference != object.1 || usn <= 0 {
        return None;
    }
    Some(Version {
        object,
        epoch: before,
        usn,
        size: file.metadata().ok()?.len(),
    })
}

fn control<'a>(file: &File, code: u32, buffer: &'a mut [u8]) -> Option<&'a [u8]> {
    let mut returned = 0;
    // SAFETY: both private control codes query the live synchronous file
    // handle. The output slice and byte count outlive the call.
    unsafe {
        DeviceIoControl(
            HANDLE(file.as_raw_handle()),
            code,
            None,
            0,
            Some(buffer.as_mut_ptr().cast()),
            buffer.len() as u32,
            Some(&raw mut returned),
            None,
        )
    }
    .ok()?;
    buffer.get(..returned as usize)
}
