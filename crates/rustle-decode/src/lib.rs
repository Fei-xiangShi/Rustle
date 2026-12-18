use std::fs::File;
use std::io::{self, BufReader};
use std::path::Path;
use std::time::Duration;

use rodio::{Decoder, Source};
use rustle_domain::formats::local_format;

mod ffmpeg;
mod pcm;

pub enum BufferEvent {
    Silence(Duration),
    Resumed,
    Seek,
}

pub type BufferObserver = Box<dyn Fn(BufferEvent) + Send>;

pub trait PlaybackSource: Source + Send {
    fn observe_buffering(&mut self, _observer: BufferObserver) {}
}

impl PlaybackSource for Decoder<BufReader<File>> {}

pub type LocalSource = Box<dyn PlaybackSource>;

#[derive(Clone, Copy, PartialEq, Eq)]
enum ReadMode {
    Playback,
    Analysis,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Backend {
    Native,
    Ffmpeg,
}

#[derive(Debug)]
pub struct AudioProbe {
    pub backend: Backend,
    pub duration: Option<Duration>,
}

#[derive(Debug, thiserror::Error)]
pub enum DecodeError {
    #[error("audio input: {0}")]
    Input(#[from] io::Error),
    #[error("unsupported or invalid audio: {0}")]
    Invalid(String),
    #[error("FFmpeg fallback: {0}")]
    Fallback(#[source] io::Error),
}

fn native(file: File) -> Result<LocalSource, DecodeError> {
    let len = file.metadata()?.len();
    Decoder::builder()
        .with_data(BufReader::new(file))
        .with_byte_len(len)
        .with_seekable(true)
        .build()
        .map(|source| Box::new(source) as LocalSource)
        .map_err(|error| DecodeError::Invalid(error.to_string()))
}

fn prepare(path: &Path, mode: ReadMode) -> Result<(LocalSource, Backend), DecodeError> {
    if !path.metadata()?.is_file() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "not a regular file").into());
    }
    match native(File::open(path)?) {
        Ok(source) => Ok((source, Backend::Native)),
        Err(error @ DecodeError::Invalid(_)) => {
            let Some(demuxer) =
                local_format(path).and_then(|format| ffmpeg::demuxer(format.container))
            else {
                return Err(error);
            };
            let source = ffmpeg::open(path, demuxer, mode).map_err(DecodeError::Fallback)?;
            Ok((Box::new(source), Backend::Ffmpeg))
        }
        Err(error) => Err(error),
    }
}

pub fn open(path: &Path) -> Result<LocalSource, DecodeError> {
    prepare(path, ReadMode::Playback).map(|(source, _)| source)
}

pub fn open_for_analysis(path: &Path) -> Result<Box<dyn Source + Send>, DecodeError> {
    let (source, _) = prepare(path, ReadMode::Analysis)?;
    Ok(source)
}

pub fn probe(path: &Path) -> Result<AudioProbe, DecodeError> {
    let (mut source, backend) = prepare(path, ReadMode::Analysis)?;
    if source.next().is_none() {
        return Err(DecodeError::Invalid("no decoded samples".into()));
    }
    let duration = source.total_duration();
    Ok(AudioProbe { backend, duration })
}
