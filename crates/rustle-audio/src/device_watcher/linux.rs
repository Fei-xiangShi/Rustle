use std::io::{self, BufRead, BufReader};
use std::net::Shutdown;
use std::os::fd::OwnedFd;
use std::os::unix::net::UnixStream;
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use super::{DeviceChangedCallback, DeviceTopologyChange, PlatformBackend};
use crate::device::{AudioDevice, get_audio_devices};
use crate::player::{PlaybackError, PlaybackResult};

pub(super) struct Backend {
    socket: UnixStream,
    stop: mpsc::Sender<()>,
    thread: Option<JoinHandle<()>>,
}

impl PlatformBackend for Backend {
    const SUPPORTED: bool = true;

    fn new(callback: DeviceChangedCallback) -> PlaybackResult<Self> {
        let unavailable = |error: io::Error| PlaybackError::ControlUnavailable(error.to_string());
        let (socket, output) = UnixStream::pair().map_err(unavailable)?;
        let input = socket.try_clone().map_err(unavailable)?;
        let (stop, stopped) = mpsc::channel();
        let thread = thread::Builder::new()
            .name("linux-device-watcher".into())
            .spawn(move || {
                let result = watch_pipewire(input, output, &callback);
                if stopped.try_recv().is_ok() {
                    return;
                }
                tracing::debug!(?result, "Switching to audio device polling");
                let mut previous = get_audio_devices();
                callback(DeviceTopologyChange {
                    default_changed: false,
                });
                while stopped.recv_timeout(Duration::from_secs(3)) == Err(RecvTimeoutError::Timeout)
                {
                    let current = get_audio_devices();
                    if let Some(change) = topology_change(&previous, &current) {
                        callback(change);
                    }
                    previous = current;
                }
            })
            .map_err(unavailable)?;
        Ok(Self {
            socket,
            stop,
            thread: Some(thread),
        })
    }

    fn stop(&mut self) {
        let _ = self.stop.send(());
        let _ = self.socket.shutdown(Shutdown::Both);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn watch_pipewire(
    input: UnixStream,
    output: UnixStream,
    callback: &DeviceChangedCallback,
) -> io::Result<()> {
    let executable = std::env::current_exe()?;
    let bin = executable
        .parent()
        .filter(|path| path.ends_with("bin"))
        .ok_or_else(|| io::Error::other("no installed helper directory"))?;
    let mut child = Command::new(bin.join("../libexec/rustle-pipewire"))
        .stdin(Stdio::piped())
        .stdout(OwnedFd::from(output))
        .stderr(Stdio::null())
        .spawn()?;
    let result = read_events(input, callback);
    let _ = child.kill();
    child.wait()?;
    result
}

fn read_events(input: UnixStream, callback: &DeviceChangedCallback) -> io::Result<()> {
    input.set_read_timeout(Some(Duration::from_secs(5)))?;
    let mut reader = BufReader::new(input);
    let mut ready = String::new();
    reader.read_line(&mut ready)?;
    if ready != "ready\n" {
        return Err(io::Error::other("PipeWire watcher unavailable"));
    }
    reader.get_ref().set_read_timeout(None)?;
    for event in reader.lines() {
        let default_changed = match event?.as_str() {
            "devices" => false,
            "default" => true,
            _ => return Err(io::Error::other("invalid PipeWire event")),
        };
        callback(DeviceTopologyChange { default_changed });
    }
    Ok(())
}

fn default_id(devices: &[AudioDevice]) -> Option<&str> {
    devices
        .iter()
        .find(|device| device.is_default)
        .map(|device| device.id.as_str())
}

fn topology_change(
    previous: &[AudioDevice],
    current: &[AudioDevice],
) -> Option<DeviceTopologyChange> {
    (previous != current).then(|| DeviceTopologyChange {
        default_changed: default_id(previous) != default_id(current),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn polling_distinguishes_hotplug_from_default_changes() {
        let speaker = AudioDevice {
            id: "speaker".into(),
            name: "Speaker".into(),
            is_default: true,
        };
        let headphones = AudioDevice {
            id: "usb".into(),
            name: "USB".into(),
            is_default: false,
        };
        let devices = [speaker, headphones];
        assert_eq!(topology_change(&devices, &devices), None);
        assert!(
            !topology_change(&devices[..1], &devices)
                .unwrap()
                .default_changed
        );
        assert!(topology_change(&devices, &[]).unwrap().default_changed);
        let mut switched = devices.clone();
        switched[0].is_default = false;
        switched[1].is_default = true;
        assert!(
            topology_change(&devices, &switched)
                .unwrap()
                .default_changed
        );
    }

    #[test]
    fn native_events_end_on_disconnect() {
        let (input, mut output) = UnixStream::pair().unwrap();
        output.write_all(b"ready\ndevices\ndefault\n").unwrap();
        drop(output);
        let (sender, receiver) = mpsc::channel();
        let callback: DeviceChangedCallback =
            Box::new(move |change| sender.send(change.default_changed).unwrap());
        read_events(input, &callback).unwrap();
        assert_eq!(receiver.try_iter().collect::<Vec<_>>(), [false, true]);
    }
}
