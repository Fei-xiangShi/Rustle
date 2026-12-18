use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Container {
    MpegAudio,
    Flac,
    Mp4,
    Adts,
    Ogg,
    Wave,
    Aiff,
    Asf,
}

pub struct AudioFormat {
    pub extensions: &'static [&'static str],
    pub mime_types: &'static [&'static str],
    pub macos_types: &'static [&'static str],
    pub container: Container,
}

pub const LOCAL_FORMATS: &[AudioFormat] = &[
    AudioFormat {
        extensions: &["mp3"],
        mime_types: &["audio/mpeg", "audio/mp3", "audio/x-mp3"],
        macos_types: &["public.mp3"],
        container: Container::MpegAudio,
    },
    AudioFormat {
        extensions: &["flac"],
        mime_types: &["audio/flac", "audio/x-flac"],
        macos_types: &["org.xiph.flac"],
        container: Container::Flac,
    },
    AudioFormat {
        extensions: &["m4a"],
        mime_types: &["audio/mp4", "audio/x-m4a"],
        macos_types: &["public.mpeg-4-audio", "com.apple.m4a-audio"],
        container: Container::Mp4,
    },
    AudioFormat {
        extensions: &["aac"],
        mime_types: &["audio/aac", "audio/x-aac", "audio/x-hx-aac-adts"],
        macos_types: &["public.aac-audio"],
        container: Container::Adts,
    },
    AudioFormat {
        extensions: &["ogg", "oga"],
        mime_types: &["audio/ogg", "audio/x-vorbis+ogg"],
        macos_types: &["org.xiph.ogg-audio"],
        container: Container::Ogg,
    },
    AudioFormat {
        extensions: &["wav"],
        mime_types: &["audio/wav", "audio/x-wav"],
        macos_types: &["com.microsoft.waveform-audio"],
        container: Container::Wave,
    },
    AudioFormat {
        extensions: &["aiff", "aif"],
        mime_types: &["audio/aiff", "audio/x-aiff"],
        macos_types: &["public.aiff-audio"],
        container: Container::Aiff,
    },
    AudioFormat {
        extensions: &["opus"],
        mime_types: &[],
        macos_types: &[],
        container: Container::Ogg,
    },
    AudioFormat {
        extensions: &["wma"],
        mime_types: &[],
        macos_types: &[],
        container: Container::Asf,
    },
];

pub fn local_format(path: &Path) -> Option<&'static AudioFormat> {
    let extension = path.extension()?.to_str()?;
    LOCAL_FORMATS.iter().find(|format| {
        format
            .extensions
            .iter()
            .any(|known| extension.eq_ignore_ascii_case(known))
    })
}

pub fn is_audio_file(path: &Path) -> bool {
    local_format(path).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn desktop_associations_match_native_formats() {
        let windows = include_str!("../../../wix/main.wxs");
        let linux = include_str!("../../../packaging/linux/life.fxs.rustle.desktop");
        let macos = include_str!("../../../.github/workflows/release.yml");
        let mut extensions = BTreeSet::new();
        for format in LOCAL_FORMATS {
            for extension in format.extensions {
                assert!(extensions.insert(extension));
                let registered = !format.mime_types.is_empty();
                assert_eq!(
                    windows.contains(&format!(r"\.{extension}\OpenWithProgids")),
                    registered
                );
                assert_eq!(
                    windows.contains(&format!(r#"\FileAssociations" Name=".{extension}""#)),
                    registered
                );
            }
            for mime in format.mime_types {
                assert!(linux.contains(&format!("{mime};")), "{mime}");
            }
            for uti in format.macos_types {
                assert!(macos.contains(&format!("<string>{uti}</string>")), "{uti}");
            }
        }
        assert!(!macos.contains("<string>public.audio</string>"));
    }
}
