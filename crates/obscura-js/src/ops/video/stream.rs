use std::io::{self, Read, Seek, SeekFrom};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use obscura_render::video::MAX_INPUT_BYTES;

const READ_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Default)]
struct Data {
    bytes: Vec<u8>,
    finished: bool,
}

type Shared = Arc<(Mutex<Data>, Condvar)>;

pub(super) struct Input {
    video: Shared,
    audio: Option<Shared>,
    bytes: usize,
}

impl Input {
    pub fn new(audio: bool) -> Self {
        Self { video: Shared::default(), audio: audio.then(Shared::default), bytes: 0 }
    }

    pub fn readers(&self) -> (Reader, Option<Reader>) {
        (Reader::new(&self.video), self.audio.as_ref().map(Reader::new))
    }

    pub fn append(&mut self, audio: bool, bytes: &[u8]) -> bool {
        let Some(shared) = (if audio { self.audio.as_ref() } else { Some(&self.video) }) else {
            return false;
        };
        let (data, available) = &**shared;
        let mut data = data.lock().unwrap();
        if data.finished || bytes.len() > MAX_INPUT_BYTES - self.bytes {
            return false;
        }
        self.bytes += bytes.len();
        data.bytes.extend_from_slice(bytes);
        available.notify_all();
        true
    }

    pub fn finish(&self) {
        for (data, available) in std::iter::once(&self.video).chain(self.audio.iter()).map(Arc::as_ref) {
            data.lock().unwrap().finished = true;
            available.notify_all();
        }
    }
}

impl Drop for Input {
    fn drop(&mut self) {
        self.finish();
    }
}

pub(super) struct Reader {
    input: Shared,
    position: usize,
    speculative_seek: bool,
}

impl Reader {
    fn new(shared: &Shared) -> Self {
        Self { input: shared.clone(), position: 0, speculative_seek: false }
    }
}

impl Read for Reader {
    fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
        if output.is_empty() {
            return Ok(0);
        }
        let (data, available) = &*self.input;
        let (data, timeout) = available.wait_timeout_while(data.lock().unwrap(), READ_TIMEOUT,
            |data| self.position >= data.bytes.len() && !data.finished && !self.speculative_seek,
        ).unwrap();
        if timeout.timed_out() {
            return Err(io::Error::new(io::ErrorKind::TimedOut, "Media stream stopped receiving data"));
        }
        if self.position >= data.bytes.len() {
            return Ok(0);
        }
        let count = output.len().min(data.bytes.len() - self.position);
        output[..count].copy_from_slice(&data.bytes[self.position..self.position + count]);
        self.position += count;
        Ok(count)
    }
}

impl Seek for Reader {
    fn seek(&mut self, from: SeekFrom) -> io::Result<u64> {
        let (data, _) = &*self.input;
        let data = data.lock().unwrap();
        let end = if data.finished { data.bytes.len() } else { MAX_INPUT_BYTES };
        let position = match from {
            SeekFrom::Start(position) => usize::try_from(position).ok(),
            SeekFrom::Current(offset) => self.position.checked_add_signed(offset.try_into().unwrap_or(isize::MIN)),
            SeekFrom::End(offset) => end.checked_add_signed(offset.try_into().unwrap_or(isize::MIN)),
        }.filter(|position| *position <= MAX_INPUT_BYTES)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "WebM seek is outside the buffer limit"))?;
        if position != self.position {
            self.speculative_seek = matches!(from, SeekFrom::Start(_)) && position > data.bytes.len();
        }
        self.position = position;
        Ok(position as u64)
    }
}
