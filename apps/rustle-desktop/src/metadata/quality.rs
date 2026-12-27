use lofty::{
    config::ParseOptions,
    file::{AudioFile, FileType},
    probe::Probe,
};
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::{Arc, OnceLock};

#[derive(Clone, Debug, Default)]
pub struct LocalQuality(Arc<OnceLock<Option<String>>>);

#[derive(Clone, Debug)]
#[must_use]
pub struct QualityResult {
    target: LocalQuality,
    label: Option<String>,
}

impl QualityResult {
    pub fn publish(self) {
        let _ = self.target.0.set(self.label);
    }
}

pub fn is_audio_path(source: &str) -> bool {
    !source.is_empty() && (Path::new(source).is_absolute() || !source.contains("://"))
}

impl LocalQuality {
    pub fn label(&self) -> Option<&str> {
        self.0.get()?.as_deref()
    }

    pub fn pending(&self) -> bool {
        self.0.get().is_none()
    }

    pub fn read(self, path: &Path) -> QualityResult {
        let label = probe(path).or_else(|| {
            let extension = path.extension()?.to_str()?;
            (!extension.is_empty()
                && extension.len() <= 6
                && extension.bytes().all(|byte| byte.is_ascii_alphanumeric()))
            .then(|| extension.to_ascii_uppercase())
        });
        QualityResult {
            target: self,
            label,
        }
    }
}

fn probe(path: &Path) -> Option<String> {
    let probe = Probe::open(path).ok()?.guess_file_type().ok()?;
    let probe = if probe.file_type() == Some(FileType::Mpeg) {
        let mut reader = probe.into_inner();
        reader.rewind().ok()?;
        if let Some(kbps) = mp3_constant_bitrate(&mut reader) {
            return Some(format!("{kbps}K"));
        }
        reader.rewind().ok()?;
        Probe::with_file_type(reader, FileType::Mpeg)
    } else {
        probe
    };
    let file = probe
        .options(ParseOptions::new().read_tags(false).read_cover_art(false))
        .read()
        .ok()?;
    let props = file.properties();
    label(
        props.bit_depth(),
        props.sample_rate(),
        props.audio_bitrate(),
    )
}

fn mp3_constant_bitrate(reader: &mut (impl Read + Seek)) -> Option<u16> {
    let mut prefix = [0; 10];
    reader.read_exact(&mut prefix).ok()?;
    let offset = if prefix.starts_with(b"ID3") {
        let length = prefix[6..].iter().try_fold(0_u64, |size, &byte| {
            (byte < 128).then_some((size << 7) | u64::from(byte))
        })?;
        10 + length
            + if prefix[3] == 4 && prefix[5] & 0x10 != 0 {
                10
            } else {
                0
            }
    } else {
        0
    };
    reader.seek(SeekFrom::Start(offset)).ok()?;
    let mut frame = [0; 40];
    reader.read_exact(&mut frame).ok()?;
    if frame[0] != 0xff || frame[1] & 0xe6 != 0xe2 || frame[2] & 0x0c == 0x0c {
        return None;
    }
    let version = (frame[1] >> 3) & 3;
    let mono = frame[3] >> 6 == 3;
    let info = match (version, mono) {
        (3, false) => 36,
        (3, true) | (0 | 2, false) => 21,
        (0 | 2, true) => 13,
        _ => return None,
    };
    if &frame[info..info + 4] != b"Info" {
        return None;
    }
    let rates = if version == 3 {
        [
            32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320,
        ]
    } else {
        [8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160]
    };
    rates
        .get(usize::from((frame[2] >> 4).checked_sub(1)?))
        .copied()
}

fn label(bits: Option<u8>, rate: Option<u32>, bitrate: Option<u32>) -> Option<String> {
    let rate = rate
        .filter(|value| *value > 0)
        .map(|value| f64::from(value) / 1000.0);
    if let (Some(bits), Some(rate)) = (bits.filter(|value| *value > 0), rate) {
        return Some(format!("{bits}bit · {rate}kHz"));
    }
    bitrate
        .filter(|value| *value > 0)
        .map(|value| format!("{value}K"))
        .or_else(|| rate.map(|rate| format!("{rate}kHz")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relative_files_are_local_but_stream_identifiers_are_not() {
        assert!(is_audio_path("音乐/歌曲.flac"));
        assert!(is_audio_path("song.mp3"));
        assert!(!is_audio_path(""));
        assert!(!is_audio_path("ncm://42"));
        assert!(!is_audio_path("https://example.invalid/song.mp3"));
    }

    #[test]
    fn constant_rate_excludes_info_frame_overhead_and_never_guesses_vbr() {
        let mut bytes = b"ID3\x04\0\0\0\0\0\x02ab\xff\xfb\xe0\x64".to_vec();
        bytes.resize(48, 0);
        bytes.extend_from_slice(b"Info");
        assert_eq!(
            mp3_constant_bitrate(&mut std::io::Cursor::new(&bytes)),
            Some(320)
        );
        bytes[48..].copy_from_slice(b"Xing");
        assert_eq!(
            mp3_constant_bitrate(&mut std::io::Cursor::new(&bytes)),
            None
        );
    }

    #[test]
    fn labels_use_measured_source_properties() {
        assert_eq!(
            label(Some(24), Some(96_000), Some(2304)).as_deref(),
            Some("24bit · 96kHz")
        );
        assert_eq!(
            label(None, Some(44_100), Some(267)).as_deref(),
            Some("267K")
        );
        assert_eq!(label(None, Some(44_100), None).as_deref(), Some("44.1kHz"));
        assert_eq!(label(Some(0), Some(0), Some(0)), None);
    }

    #[test]
    fn background_probe_cannot_change_a_laid_out_row() {
        let row = LocalQuality::default();
        let worker = row.clone();
        let before = row.label().map(str::to_owned);
        let result = std::thread::spawn(move || worker.read(Path::new("missing.flac")))
            .join()
            .unwrap();
        assert_eq!(row.label(), before.as_deref());
        assert!(row.pending());
        result.publish();
        assert_eq!(row.label(), Some("FLAC"));
    }

    #[test]
    fn stale_results_cannot_replace_a_new_slot_or_overwrite_a_completed_probe() {
        let old = LocalQuality::default();
        let late = old.clone().read(Path::new("missing.mp3"));
        let current = LocalQuality::default();
        old.clone().read(Path::new("missing")).publish();
        late.publish();
        assert!(!old.pending());
        assert_eq!(old.label(), None);
        assert!(current.pending());
    }

    #[test]
    fn reads_pcm_without_tags_and_reuses_the_result() {
        let path = crate::cache::unique_temp_path(&std::env::temp_dir().join("quality"))
            .with_extension("wav");
        let mut bytes = b"RIFF\x34\xb1\x02\0WAVEfmt \x10\0\0\0\x01\0\x02\0\x44\xac\0\0\x10\xb1\x02\0\x04\0\x10\0data\x10\xb1\x02\0".to_vec();
        bytes.resize(176444, 0);
        std::fs::write(&path, bytes).unwrap();
        let slot = LocalQuality::default();
        slot.clone().read(&path).publish();
        std::fs::remove_file(&path).unwrap();
        assert!(!slot.pending());
        assert_eq!(slot.label(), Some("16bit · 44.1kHz"));
    }
}
