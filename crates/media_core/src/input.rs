//! A demuxer owns its input for the lifetime of the reader, but the worker
//! predicate belongs only to the current synchronous operation. Check it at
//! buffered I/O boundaries, including calls made inside an opaque provider.
use std::{
    fs::File,
    io::{self, Read, Seek, SeekFrom},
};
use symphonia::core::io::MediaSource;

scoped_tls_hkt::scoped_thread_local!(static ACTIVE: for<'a> &'a dyn Fn() -> bool);

pub(super) fn run<T>(
    alive: &dyn Fn() -> bool,
    operation: impl FnOnce() -> io::Result<T>,
) -> io::Result<T> {
    crate::check_active(alive)?;
    let result = ACTIVE.set(alive, operation);
    // Demuxers may translate an I/O failure during format detection.
    crate::check_active(alive)?;
    result
}

fn check_io() -> io::Result<()> {
    if ACTIVE.is_set() && !ACTIVE.with(|alive| alive()) {
        // Read::read_exact retries Interrupted. Stop provider retries here and
        // return Interrupted from the public operation boundary above.
        return Err(io::Error::other("Media request canceled"));
    }
    Ok(())
}

pub(super) struct Input(pub File);
impl Read for Input {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        check_io()?;
        self.0.read(buf)
    }
}
impl Seek for Input {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        check_io()?;
        self.0.seek(pos)
    }
}
impl MediaSource for Input {
    fn is_seekable(&self) -> bool {
        true
    }
    fn byte_len(&self) -> Option<u64> {
        self.0.metadata().ok().map(|m| m.len())
    }
}
