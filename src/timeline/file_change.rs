//! Cheap short-lived evidence for deferring the first full marker verification.
//! Never persist this observation or use it to identify audio after relocation.
use crate::store::NativeFile;
use std::{fs::File, path::Path};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct FileChange(NativeFile, i128);

impl FileChange {
    pub fn read(path: &Path) -> Option<Self> {
        let file = File::open(path).ok()?;
        Some(Self(NativeFile::of(&file)?, change_time(&file)?))
    }
}

#[cfg(windows)]
fn change_time(file: &File) -> Option<i128> {
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::{
        Foundation::HANDLE,
        Storage::FileSystem::{FILE_BASIC_INFO, FileBasicInfo, GetFileInformationByHandleEx},
    };
    let mut basic = FILE_BASIC_INFO::default();
    // SAFETY: the live file handle and the sized output outlast the call.
    unsafe {
        GetFileInformationByHandleEx(
            HANDLE(file.as_raw_handle()),
            FileBasicInfo,
            (&raw mut basic).cast(),
            size_of::<FILE_BASIC_INFO>() as u32,
        )
    }
    .ok()?;
    (basic.ChangeTime > 0).then_some(i128::from(basic.ChangeTime))
}

#[cfg(unix)]
fn change_time(file: &File) -> Option<i128> {
    use std::os::unix::fs::MetadataExt;
    let meta = file.metadata().ok()?;
    Some(i128::from(meta.ctime()) * 1_000_000_000 + i128::from(meta.ctime_nsec()))
}
