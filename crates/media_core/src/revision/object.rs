use std::fs;

/// Catalog lookup evidence scoped to a filesystem. An ID can be reused
/// after deletion and does not attest to file contents.
#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct NativeFile(pub i64, pub i64);

pub(super) fn same_open_object(first: &fs::File, second: &fs::File) -> std::io::Result<bool> {
    #[cfg(windows)]
    {
        use std::{ffi::c_void, os::windows::io::AsRawHandle};
        use windows::Win32::{
            Foundation::HANDLE,
            Storage::FileSystem::{FILE_ID_INFO, FileIdInfo, GetFileInformationByHandleEx},
        };
        fn id(file: &fs::File) -> Option<(u64, [u8; 16])> {
            let mut info = FILE_ID_INFO::default();
            // SAFETY: the live file handle and sized output last through this call.
            unsafe {
                GetFileInformationByHandleEx(
                    HANDLE(file.as_raw_handle()),
                    FileIdInfo,
                    (&raw mut info).cast::<c_void>(),
                    size_of::<FILE_ID_INFO>() as u32,
                )
            }
            .ok()?;
            Some((info.VolumeSerialNumber, info.FileId.Identifier))
        }
        let a = id(first);
        let b = id(second);
        if a.is_some() || b.is_some() {
            return Ok(a == b);
        }
    }
    // Both handles stay live, so their indices cannot be recycled here.
    Ok(same_file::Handle::from_file(first.try_clone()?)?
        == same_file::Handle::from_file(second.try_clone()?)?)
}

impl NativeFile {
    pub fn of(file: &fs::File) -> Option<Self> {
        let (volume, index) = file_identity(file);
        Some(Self(volume?, index.filter(|&id| id != 0)?))
    }
}

#[cfg(windows)]
fn file_identity(file: &fs::File) -> (Option<i64>, Option<i64>) {
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::{
        Foundation::HANDLE,
        Storage::FileSystem::{BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle},
    };
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: the handle belongs to `file`, which outlives the call.
    match unsafe { GetFileInformationByHandle(HANDLE(file.as_raw_handle()), &mut info) } {
        Ok(()) => (
            Some(i64::from(info.dwVolumeSerialNumber)),
            Some(((u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow)) as i64),
        ),
        Err(_) => (None, None),
    }
}
#[cfg(unix)]
fn file_identity(file: &fs::File) -> (Option<i64>, Option<i64>) {
    use std::os::unix::fs::MetadataExt;
    file.metadata().map_or((None, None), |m| {
        (Some(m.dev() as i64), Some(m.ino() as i64))
    })
}
