use std::io;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender, SyncSender, TryRecvError};
use std::time::{Duration, Instant};

use rodio::{ChannelCount, SampleRate, Source, source::SeekError};

use crate::{BufferEvent, BufferObserver, PlaybackSource, ReadMode};

const BUFFER_BLOCKS: usize = 8;
const SILENCE_FRAMES: u16 = 32;
const STALL_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Format {
    pub channels: ChannelCount,
    pub rate: SampleRate,
}

pub(super) struct Block {
    pub format: Format,
    pub samples: Vec<f32>,
}

type Blocks = Receiver<io::Result<Block>>;

pub(super) struct Request {
    pub position: Duration,
    pub output: SyncSender<io::Result<Block>>,
}

fn request(worker: &Sender<Request>, position: Duration) -> io::Result<Blocks> {
    let (output, blocks) = mpsc::sync_channel(BUFFER_BLOCKS);
    worker
        .send(Request { position, output })
        .map_err(|_| io::ErrorKind::BrokenPipe)?;
    Ok(blocks)
}

fn receive(blocks: &Blocks) -> io::Result<Block> {
    blocks
        .recv_timeout(STALL_TIMEOUT)
        .map_err(|error| match error {
            mpsc::RecvTimeoutError::Timeout => io::ErrorKind::TimedOut,
            mpsc::RecvTimeoutError::Disconnected => io::ErrorKind::UnexpectedEof,
        })?
}

pub(super) struct Stream {
    worker: Sender<Request>,
    blocks: Blocks,
    samples: std::vec::IntoIter<f32>,
    format: Format,
    duration: Option<Duration>,
    mode: ReadMode,
    silence_left: u16,
    stalled_since: Option<Instant>,
    ended: bool,
    observer: Option<BufferObserver>,
}

impl Stream {
    pub fn start(
        worker: Sender<Request>,
        duration: Receiver<Option<Duration>>,
        mode: ReadMode,
    ) -> io::Result<Self> {
        let blocks = request(&worker, Duration::ZERO)?;
        let first = receive(&blocks)?;
        Ok(Self {
            worker,
            blocks,
            samples: first.samples.into_iter(),
            format: first.format,
            duration: duration
                .recv_timeout(Duration::from_millis(100))
                .ok()
                .flatten(),
            mode,
            silence_left: 0,
            stalled_since: None,
            ended: false,
            observer: None,
        })
    }

    fn install(&mut self, block: Block) -> io::Result<()> {
        if block.format != self.format {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "PCM format changed",
            ));
        }
        self.samples = block.samples.into_iter();
        self.resume();
        Ok(())
    }

    fn resume(&mut self) {
        if self.stalled_since.take().is_some()
            && let Some(observer) = &self.observer
        {
            observer(BufferEvent::Resumed);
        }
    }

    fn refill(&mut self) -> io::Result<Option<f32>> {
        let block = match self.mode {
            ReadMode::Analysis => match self.blocks.recv_timeout(STALL_TIMEOUT) {
                Ok(block) => block?,
                Err(mpsc::RecvTimeoutError::Disconnected) => return Ok(None),
                Err(mpsc::RecvTimeoutError::Timeout) => return Err(io::ErrorKind::TimedOut.into()),
            },
            ReadMode::Playback => match self.blocks.try_recv() {
                Ok(block) => block?,
                Err(TryRecvError::Disconnected) => return Ok(None),
                Err(TryRecvError::Empty) => {
                    if self
                        .stalled_since
                        .get_or_insert_with(Instant::now)
                        .elapsed()
                        >= STALL_TIMEOUT
                    {
                        return Err(io::ErrorKind::TimedOut.into());
                    }
                    self.silence_left = self.channels().get() * SILENCE_FRAMES - 1;
                    if let Some(observer) = &self.observer {
                        observer(BufferEvent::Silence(Duration::from_secs_f64(
                            f64::from(SILENCE_FRAMES) / f64::from(self.sample_rate().get()),
                        )));
                    }
                    return Ok(Some(0.0));
                }
            },
        };
        self.install(block)?;
        Ok(self.samples.next())
    }
}

impl Iterator for Stream {
    type Item = f32;

    fn next(&mut self) -> Option<f32> {
        if let Some(sample) = self.samples.next() {
            return Some(sample);
        }
        if self.ended {
            return None;
        }
        if self.silence_left != 0 {
            self.silence_left -= 1;
            return Some(0.0);
        }
        match self.refill() {
            Ok(Some(sample)) => return Some(sample),
            Ok(None) => (),
            Err(error) => tracing::warn!(%error, "PCM stream interrupted"),
        }
        self.resume();
        self.ended = true;
        None
    }
}

impl Source for Stream {
    fn current_span_len(&self) -> Option<usize> {
        self.ended.then_some(0)
    }

    fn channels(&self) -> ChannelCount {
        self.format.channels
    }

    fn sample_rate(&self) -> SampleRate {
        self.format.rate
    }

    fn total_duration(&self) -> Option<Duration> {
        self.duration
    }

    fn try_seek(&mut self, position: Duration) -> Result<(), SeekError> {
        let position = self.duration.map_or(position, |end| position.min(end));
        let seek_error = |error| SeekError::Other(Arc::new(error));
        self.blocks = request(&self.worker, position).map_err(seek_error)?;
        self.samples = Vec::new().into_iter();
        self.silence_left = 0;
        self.stalled_since = None;
        if let Some(observer) = &self.observer {
            observer(BufferEvent::Seek);
        }
        self.ended = self.duration == Some(position);
        if !self.ended && self.mode == ReadMode::Analysis {
            let first = receive(&self.blocks).map_err(seek_error)?;
            self.install(first).map_err(seek_error)?;
        }
        Ok(())
    }
}

impl PlaybackSource for Stream {
    fn observe_buffering(&mut self, observer: BufferObserver) {
        self.observer = Some(observer);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stereo(samples: [f32; 2]) -> io::Result<Block> {
        Ok(Block {
            format: Format {
                channels: ChannelCount::new(2).unwrap(),
                rate: SampleRate::new(48_000).unwrap(),
            },
            samples: samples.into(),
        })
    }

    fn playback() -> (Stream, Receiver<Request>, Request) {
        let (worker, requests) = mpsc::channel::<Request>();
        let (duration, metadata) = mpsc::channel();
        duration.send(Some(Duration::from_secs(60))).unwrap();
        let producer = std::thread::spawn(move || {
            let initial = requests.recv().unwrap();
            initial.output.send(stereo([0.1, 0.2])).unwrap();
            (requests, initial)
        });
        let stream = Stream::start(worker, metadata, ReadMode::Playback).unwrap();
        let (requests, initial) = producer.join().unwrap();
        (stream, requests, initial)
    }

    #[test]
    fn starvation_emits_whole_frames_and_recovers() {
        let (mut stream, _requests, initial) = playback();
        let (events, received) = mpsc::channel();
        stream.observe_buffering(Box::new(move |event| events.send(event).unwrap()));
        assert_eq!(stream.by_ref().take(2).collect::<Vec<_>>(), [0.1, 0.2]);
        assert_eq!(stream.next(), Some(0.0));
        initial.output.send(stereo([0.3, 0.4])).unwrap();
        assert!(
            stream
                .by_ref()
                .take(usize::from(SILENCE_FRAMES) * 2 - 1)
                .all(|sample| sample == 0.0)
        );
        assert_eq!(stream.next(), Some(0.3));
        assert_eq!(stream.next(), Some(0.4));
        assert!(matches!(received.try_recv(), Ok(BufferEvent::Silence(_))));
        assert!(matches!(received.try_recv(), Ok(BufferEvent::Resumed)));
        drop(initial);
        assert_eq!(stream.next(), None);
    }

    #[test]
    fn seek_and_drop_disconnect_even_a_full_producer() {
        let (mut stream, requests, initial) = playback();
        for _ in 0..BUFFER_BLOCKS {
            initial.output.try_send(stereo([0.3, 0.4])).unwrap();
        }
        assert!(matches!(
            initial.output.try_send(stereo([0.3, 0.4])),
            Err(mpsc::TrySendError::Full(_))
        ));
        stream.try_seek(Duration::from_secs(5)).unwrap();
        assert!(initial.output.send(stereo([0.3, 0.4])).is_err());
        let stale = requests.try_recv().unwrap();
        stream.try_seek(Duration::from_secs(9)).unwrap();
        assert!(stale.output.send(stereo([0.5, 0.6])).is_err());
        let latest = requests.try_recv().unwrap();
        assert_eq!(latest.position, Duration::from_secs(9));
        latest.output.send(stereo([0.7, 0.8])).unwrap();
        assert_eq!(stream.next(), Some(0.7));
        drop(stream);
        assert!(latest.output.send(stereo([0.7, 0.8])).is_err());
        assert!(matches!(
            requests.try_recv(),
            Err(TryRecvError::Disconnected)
        ));
    }
}
