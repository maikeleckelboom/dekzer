//! An overlapped read-handle oplock on a separately opened stream.
use super::{event, handle};
use std::{
    cell::UnsafeCell,
    fs::File,
    os::windows::io::{FromRawHandle, OwnedHandle},
    sync::Arc,
};
use windows::Win32::{
    Foundation::{ERROR_IO_PENDING, GENERIC_READ, WAIT_TIMEOUT},
    Storage::FileSystem::{
        FILE_FLAG_OVERLAPPED, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, ReOpenFile,
    },
    System::{
        IO::{CancelIoEx, DeviceIoControl, GetOverlappedResult, OVERLAPPED},
        Ioctl::{
            FSCTL_REQUEST_OPLOCK, OPLOCK_LEVEL_CACHE_HANDLE, OPLOCK_LEVEL_CACHE_READ,
            REQUEST_OPLOCK_CURRENT_VERSION, REQUEST_OPLOCK_INPUT_BUFFER,
            REQUEST_OPLOCK_INPUT_FLAG_REQUEST, REQUEST_OPLOCK_OUTPUT_BUFFER,
        },
        Threading::WaitForSingleObject,
    },
};

struct Operation {
    overlapped: OVERLAPPED,
    input: REQUEST_OPLOCK_INPUT_BUFFER,
    output: REQUEST_OPLOCK_OUTPUT_BUFFER,
}

pub(super) struct Watch {
    file: File,
    pub(super) done: Arc<OwnedHandle>,
    operation: Box<UnsafeCell<Operation>>,
}

// SAFETY: Windows holds stable pointers into the boxed operation until its
// completion. Rust never reads those fields while the request is outstanding.
// The cache mutex serializes ownership, and Drop drains the I/O before freeing it.
unsafe impl Send for Watch {}

impl Watch {
    pub(super) fn request(pin: &File) -> Option<Self> {
        let done = Arc::new(event(true)?);
        // SAFETY: ReOpenFile opens the pinned stream as a separate overlapped
        // file object. File owns the returned handle and issues one FSCTL.
        let file = unsafe {
            File::from_raw_handle(
                ReOpenFile(
                    handle(pin),
                    GENERIC_READ.0,
                    FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                    FILE_FLAG_OVERLAPPED,
                )
                .ok()?
                .0,
            )
        };
        let operation = Box::new(UnsafeCell::new(Operation {
            overlapped: OVERLAPPED {
                hEvent: handle(&*done),
                ..Default::default()
            },
            input: REQUEST_OPLOCK_INPUT_BUFFER {
                StructureVersion: REQUEST_OPLOCK_CURRENT_VERSION as u16,
                StructureLength: size_of::<REQUEST_OPLOCK_INPUT_BUFFER>() as u16,
                RequestedOplockLevel: OPLOCK_LEVEL_CACHE_READ | OPLOCK_LEVEL_CACHE_HANDLE,
                Flags: REQUEST_OPLOCK_INPUT_FLAG_REQUEST,
            },
            output: REQUEST_OPLOCK_OUTPUT_BUFFER::default(),
        }));
        let p = operation.get();
        // SAFETY: all three buffers have stable addresses through completion.
        // ERROR_IO_PENDING is the documented grant; all other results miss.
        let result = unsafe {
            DeviceIoControl(
                handle(&file),
                FSCTL_REQUEST_OPLOCK,
                Some((&raw const (*p).input).cast()),
                size_of::<REQUEST_OPLOCK_INPUT_BUFFER>() as u32,
                Some((&raw mut (*p).output).cast()),
                size_of::<REQUEST_OPLOCK_OUTPUT_BUFFER>() as u32,
                None,
                Some(&raw mut (*p).overlapped),
            )
        };
        if result.err()?.code() != ERROR_IO_PENDING.to_hresult() {
            return None;
        }
        Some(Self {
            file,
            done,
            operation,
        })
    }

    pub(super) fn intact(&self) -> bool {
        // SAFETY: the manual-reset event stays alive throughout the poll.
        unsafe { WaitForSingleObject(handle(&*self.done), 0) == WAIT_TIMEOUT }
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        // SAFETY: the only I/O on this handle owns the boxed OVERLAPPED. Cancel
        // a pending request, or observe its break; closing this handle then
        // acknowledges any break. Both paths finish before releasing the box.
        unsafe {
            let overlapped = &raw const (*self.operation.get()).overlapped;
            let _ = CancelIoEx(handle(&self.file), Some(overlapped));
            let _ = GetOverlappedResult(handle(&self.file), overlapped, &mut 0, true);
        }
    }
}
