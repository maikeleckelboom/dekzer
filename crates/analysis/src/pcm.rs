use anyhow::{Context, Result, ensure};
use media_core::{AudioReader, MediaSource, StereoMix, VerifiedSource};
use std::ops::Range;

/// The source is already verified and its selected timeline is exact. Only
/// independently decodable frames may skip PCM across gaps. Lossy streams
/// start with their exact decoder history, including on checkpoint recovery.
pub(crate) struct Cursor {
    reader: AudioReader,
    seek_exact: bool,
    position: u64,
    mix: StereoMix,
    block: Vec<[f32; 2]>,
    offset: usize,
}

impl Cursor {
    pub fn new(
        source: &VerifiedSource,
        mut reader: AudioReader,
        seek_exact: bool,
        first: u64,
        alive: &dyn Fn() -> bool,
    ) -> Result<Self> {
        if seek_exact {
            reader.seek_while(first, alive)?;
        } else {
            reader = MediaSource::from_file_while(source.reader()?, alive)?.reconstruct_while(
                Some(reader.stream_id()),
                first,
                alive,
            )?;
        }
        Ok(Self {
            reader,
            seek_exact,
            position: first,
            mix: Default::default(),
            block: Vec::new(),
            offset: 0,
        })
    }

    pub fn visit(
        &mut self,
        range: Range<u64>,
        alive: &dyn Fn() -> bool,
        mut visit: impl FnMut(u64, &[[f32; 2]]) -> Result<()>,
    ) -> Result<()> {
        ensure!(
            range.start >= self.position && range.end >= range.start,
            "Invalid forward PCM range"
        );
        let buffered_end = self.position + (self.block.len() - self.offset) as u64;
        if self.seek_exact && range.start > buffered_end {
            self.reader.seek_while(range.start, alive)?;
            self.block.clear();
            self.offset = 0;
            self.position = range.start;
        }
        while self.position < range.end {
            if self.offset == self.block.len() {
                let _decoding = crate::timing::start(crate::timing::Stage::Decode);
                let block = self
                    .reader
                    .next_block_while(alive)?
                    .context("Unexpected source end")?;
                ensure!(
                    block.first_frame == self.position && block.frames() > 0,
                    "Discontinuous source frames"
                );
                self.block.clear();
                self.offset = 0;
                self.mix
                    .visit(block.layout, block.samples, |pair| self.block.push(pair))?;
            }
            let n =
                (self.block.len() - self.offset).min(usize::try_from(range.end - self.position)?);
            let skip = (range.start.saturating_sub(self.position)).min(n as u64) as usize;
            if skip < n {
                visit(
                    self.position + skip as u64,
                    &self.block[self.offset + skip..self.offset + n],
                )?;
            }
            self.position += n as u64;
            self.offset += n;
        }
        Ok(())
    }
}
