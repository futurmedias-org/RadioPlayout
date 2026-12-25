//! Lecture par petits morceaux d'un flux qui ne se lit que par gros blocs (`BlockAlignReductionStream`).

use std::collections::VecDeque;

use radio_audio::AudioError;

use super::wave_format::WaveFormat;
use super::wave_stream::WaveStream;

pub(crate) struct BlockAlignReductionStream {
    source: Box<dyn WaveStream>,
    position: i64,
    /// Octets lus d'avance ; le premier est a `buffer_start`. Jamais plus de quatre secondes : le surplus d'une lecture est perdu.
    buffer: VecDeque<u8>,
    capacity: usize,
    buffer_start: i64,
    scratch: Vec<u8>,
}

impl BlockAlignReductionStream {
    pub fn new(source: Box<dyn WaveStream>) -> Self {
        let capacity = source.wave_format().average_bytes_per_second as usize * 4;
        BlockAlignReductionStream {
            source,
            position: 0,
            buffer: VecDeque::with_capacity(capacity),
            capacity,
            buffer_start: 0,
            scratch: Vec::new(),
        }
    }
}

impl WaveStream for BlockAlignReductionStream {
    fn wave_format(&self) -> &WaveFormat {
        self.source.wave_format()
    }

    fn length(&self) -> i64 {
        self.source.length()
    }

    fn position(&self) -> i64 {
        self.position
    }

    fn set_position(&mut self, position: i64) -> Result<(), AudioError> {
        if self.position == position {
            return Ok(());
        }
        let format = self.source.wave_format();
        if self.position % (format.bytes_per_frame() as i64).max(1) != 0 {
            return Err(AudioError::InvalidArgument("Position must be block aligned".to_owned()));
        }
        let source_position = position - position % i64::from(format.block_align).max(1);
        if self.source.position() != source_position {
            self.source.set_position(source_position)?;
            self.buffer.clear();
            self.buffer_start = self.source.position();
        }
        self.position = position;
        Ok(())
    }

    fn read(&mut self, buffer: &mut [u8]) -> Result<usize, AudioError> {
        let block_align = usize::from(self.source.wave_format().block_align).max(1);
        let wanted = buffer.len().next_multiple_of(block_align);
        self.scratch.resize(self.scratch.len().max(wanted), 0);
        while self.buffer_start + (self.buffer.len() as i64) < self.position + buffer.len() as i64 {
            let read = self.source.read(&mut self.scratch[..wanted])?;
            let room = self.capacity - self.buffer.len();
            self.buffer.extend(&self.scratch[..read.min(room)]);
            if read == 0 {
                break;
            }
        }
        if self.buffer_start < self.position {
            let skipped = usize::try_from(self.position - self.buffer_start).unwrap_or(usize::MAX);
            self.buffer.drain(..skipped.min(self.buffer.len()));
        }
        let read = buffer.len().min(self.buffer.len());
        for (to, from) in buffer.iter_mut().zip(self.buffer.drain(..read)) {
            *to = from;
        }
        self.position += read as i64;
        self.buffer_start = self.position;
        Ok(read)
    }
}
