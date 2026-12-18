use std::env;
use std::io::{self, BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::Duration;

use rustle_domain::formats::Container;

use crate::ReadMode;
use crate::pcm::{Block, Format, Request, Stream};

pub(super) fn demuxer(container: Container) -> Option<&'static str> {
    match container {
        Container::Ogg => Some("ogg"),
        Container::Asf => Some("asf"),
        _ => None,
    }
}

fn executable() -> Option<PathBuf> {
    if let Some(value) = env::var_os("RUSTLE_FFMPEG") {
        let path = PathBuf::from(value);
        return (path.is_absolute() && path.is_file()).then_some(path);
    }
    let name = if cfg!(windows) {
        "ffmpeg.exe"
    } else {
        "ffmpeg"
    };
    env::split_paths(&env::var_os("PATH")?)
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join(name))
        .find(|path| path.is_file())
}

pub(super) fn open(path: &Path, demuxer: &'static str, mode: ReadMode) -> io::Result<Stream> {
    let binary = executable()
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "FFmpeg unavailable or disabled"))?;
    let input = std::path::absolute(path)?;
    let (worker, requests) = mpsc::channel();
    let (duration_tx, duration) = mpsc::channel();
    thread::Builder::new()
        .name("ffmpeg-control".into())
        .spawn(move || {
            supervise(requests, &binary, &input, demuxer, duration_tx);
        })?;
    Stream::start(worker, duration, mode)
}

fn supervise(
    requests: Receiver<Request>,
    binary: &Path,
    input: &Path,
    demuxer: &str,
    duration: Sender<Option<Duration>>,
) {
    let mut duration = Some(duration);
    let mut pending = None;
    while let Some(mut request) = pending.take().or_else(|| requests.recv().ok()) {
        if let Some(latest) = requests.try_iter().last() {
            request = latest;
        }
        let mut child = match launch(binary, input, demuxer, request.position, duration.take()) {
            Ok(child) => child,
            Err(error) => {
                let _ = request.output.send(Err(error));
                continue;
            }
        };
        let stdout = child.stdout.take().expect("piped FFmpeg output");
        let reader = thread::Builder::new()
            .name("ffmpeg-pcm".into())
            .spawn(move || {
                if let Err(error) = pump(stdout, &request.output) {
                    let _ = request.output.send(Err(error));
                }
            });
        if reader.is_err() {
            terminate(&mut child);
            return;
        }
        loop {
            match requests.recv_timeout(Duration::from_millis(100)) {
                Ok(next) => {
                    terminate(&mut child);
                    pending = Some(next);
                    break;
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    terminate(&mut child);
                    return;
                }
                Err(mpsc::RecvTimeoutError::Timeout) => match child.try_wait() {
                    Ok(None) => continue,
                    Ok(Some(status)) => {
                        if !status.success() {
                            tracing::warn!(%status, "FFmpeg exited with an error");
                        }
                        break;
                    }
                    Err(_) => {
                        terminate(&mut child);
                        return;
                    }
                },
            }
        }
    }
}

fn terminate(child: &mut Child) {
    let _ = child.kill();
    let _ = child.wait();
}

fn launch(
    binary: &Path,
    input: &Path,
    demuxer: &str,
    position: Duration,
    duration: Option<Sender<Option<Duration>>>,
) -> io::Result<Child> {
    let mut command = Command::new(binary);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000);
    }
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(if duration.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        });
    command.args([
        "-nostdin",
        "-hide_banner",
        "-nostats",
        "-xerror",
        "-protocol_whitelist",
        "file",
        "-f",
        demuxer,
    ]);
    if !position.is_zero() {
        command
            .arg("-ss")
            .arg(format!("{}us", position.as_micros()));
    }
    let mut child = command
        .arg("-i")
        .arg(input)
        .args([
            "-map",
            "0:a:0",
            "-map_metadata",
            "-1",
            "-c:a",
            "pcm_f32be",
            "-f",
            "au",
            "pipe:1",
        ])
        .spawn()?;
    if let Some(duration) = duration {
        let stderr = child.stderr.take().expect("piped FFmpeg diagnostics");
        if let Err(error) = thread::Builder::new()
            .name("ffmpeg-duration".into())
            .spawn(move || {
                let mut reader = BufReader::new(stderr);
                let value = reader
                    .by_ref()
                    .take(65536)
                    .split(b'\n')
                    .map_while(Result::ok)
                    .find_map(|line| parse_duration(&line));
                let _ = duration.send(value);
                let _ = io::copy(&mut reader, &mut io::sink());
            })
        {
            terminate(&mut child);
            return Err(error);
        }
    }
    Ok(child)
}

fn parse_duration(line: &[u8]) -> Option<Duration> {
    let time = std::str::from_utf8(line)
        .ok()?
        .strip_prefix("  Duration: ")?
        .split(',')
        .next()?;
    let (hours, rest) = time.split_once(':')?;
    let (minutes, seconds) = rest.split_once(':')?;
    let seconds = hours.parse::<u32>().ok()? as f64 * 3600.0
        + minutes.parse::<u8>().ok()? as f64 * 60.0
        + seconds.parse::<f64>().ok()?;
    Duration::try_from_secs_f64(seconds)
        .ok()
        .filter(|value| !value.is_zero())
}

fn au_format(input: &mut impl Read) -> io::Result<Format> {
    let mut header = [0; 24];
    input.read_exact(&mut header)?;
    let field = |offset| u32::from_be_bytes(header[offset..offset + 4].try_into().unwrap());
    let offset = field(4);
    let rate = field(16);
    let channels = field(20);
    if &header[..4] != b".snd"
        || field(12) != 6
        || !(24..=65536).contains(&offset)
        || !(1..=32).contains(&channels)
        || !(1..=768000).contains(&rate)
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid Float32 AU header",
        ));
    }
    io::copy(&mut input.take(u64::from(offset - 24)), &mut io::sink())?;
    Ok(Format {
        channels: (channels as u16).try_into().unwrap(),
        rate: rate.try_into().unwrap(),
    })
}

fn pump(mut input: impl Read, output: &mpsc::SyncSender<io::Result<Block>>) -> io::Result<()> {
    let format = au_format(&mut input)?;
    let frame_size = usize::from(format.channels.get()) * 4;
    let capacity = 16384 / frame_size * frame_size;
    let mut bytes = Vec::with_capacity(capacity);
    loop {
        bytes.clear();
        let len = input
            .by_ref()
            .take(capacity as u64)
            .read_to_end(&mut bytes)?;
        if len == 0 {
            return Ok(());
        }
        if !len.is_multiple_of(frame_size) {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        let samples = bytes
            .as_chunks::<4>()
            .0
            .iter()
            .copied()
            .map(f32::from_be_bytes)
            .collect();
        if output.send(Ok(Block { format, samples })).is_err() {
            return Ok(());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn au(samples: &[f32]) -> Vec<u8> {
        [0x2e736e64, 24, u32::MAX, 6, 96_000, 2]
            .into_iter()
            .flat_map(u32::to_be_bytes)
            .chain(samples.iter().flat_map(|sample| sample.to_be_bytes()))
            .collect()
    }

    #[test]
    fn preserves_float_precision_and_interleaved_channels() {
        let samples = [0.0000001, -0.0000001, 1.25, -1.25];
        let (output, blocks) = mpsc::sync_channel(1);
        pump(au(&samples).as_slice(), &output).unwrap();
        let block = blocks.try_recv().unwrap().unwrap();
        assert_eq!(block.format.channels.get(), 2);
        assert_eq!(block.format.rate.get(), 96_000);
        assert_eq!(block.samples, samples);
    }

    #[test]
    fn rejects_invalid_header_and_incomplete_frames() {
        let (output, _blocks) = mpsc::sync_channel(1);
        assert!(pump([0; 24].as_slice(), &output).is_err());
        assert!(pump(au(&[1.0]).as_slice(), &output).is_err());
    }

    #[test]
    fn unknown_duration_is_not_invented() {
        assert_eq!(
            parse_duration(b"  Duration: 01:02:03.45, start: 0.0"),
            Some(Duration::from_millis(3_723_450))
        );
        assert_eq!(parse_duration(b"  Duration: N/A, bitrate: N/A"), None);
    }
}
