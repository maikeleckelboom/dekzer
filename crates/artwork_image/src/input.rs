//! Buffer seeks within the current read window. The JPEG codec frequently
//! backs up a few bytes while unescaping entropy-coded data. An admitted
//! reader also stops at the original file length if the file later grows.
use std::{
    fs::File,
    io::{self, BufRead, BufReader, Read, Seek, SeekFrom},
};

pub(super) struct Input<'a> {
    reader: BufReader<File>,
    position: u64,
    length: u64,
    active: &'a dyn Fn() -> bool,
}
impl<'a> Input<'a> {
    pub fn new(
        mut file: File,
        offset: u64,
        length: u64,
        active: &'a dyn Fn() -> bool,
    ) -> io::Result<Self> {
        file.seek(SeekFrom::Start(offset))?;
        Ok(Self {
            reader: BufReader::with_capacity(64 << 10, file),
            position: 0,
            length,
            active,
        })
    }
}
impl BufRead for Input<'_> {
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        let remaining = self.length - self.position;
        if remaining == 0 {
            return Ok(&[]);
        }
        if self.reader.buffer().is_empty() && !(self.active)() {
            return Err(io::Error::other("Artwork decode canceled"));
        }
        let buffer = self.reader.fill_buf()?;
        Ok(&buffer[..buffer.len().min(remaining as usize)])
    }
    fn consume(&mut self, amount: usize) {
        self.reader.consume(amount);
        self.position += amount as u64;
    }
}
impl Read for Input<'_> {
    fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
        let available = self.fill_buf()?;
        let n = output.len().min(available.len());
        output[..n].copy_from_slice(&available[..n]);
        self.consume(n);
        Ok(n)
    }
}
impl Seek for Input<'_> {
    fn seek(&mut self, from: SeekFrom) -> io::Result<u64> {
        let target = match from {
            SeekFrom::Start(n) => Some(n),
            SeekFrom::Current(n) => self.position.checked_add_signed(n),
            SeekFrom::End(n) => self.length.checked_add_signed(n),
        }
        .filter(|n| *n <= self.length)
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "Image seek outside admitted length",
            )
        })?;
        // length is bounded at admission and both positions fit i64.
        self.reader
            .seek_relative(target as i64 - self.position as i64)?;
        self.position = target;
        Ok(target)
    }
    fn stream_position(&mut self) -> io::Result<u64> {
        Ok(self.position)
    }
}
