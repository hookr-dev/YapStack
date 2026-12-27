use thiserror::Error;

#[derive(Debug, Error)]
pub enum AudioError {
    #[error("failed to initialize audio device: {0}")]
    DeviceInit(String),

    #[error("audio capture error: {0}")]
    Capture(String),

    #[error("unsupported audio format: {0}")]
    UnsupportedFormat(String),

    #[error("no audio devices available")]
    NoDevicesAvailable,

    #[error("device not found: {0}")]
    DeviceNotFound(String),

    #[error("failed to build audio stream: {0}")]
    StreamBuild(String),

    #[error("permission denied: {0}")]
    PermissionDenied(String),

    #[error("platform not supported for this operation")]
    PlatformNotSupported,

    #[error("capture is already running")]
    AlreadyRunning,

    #[error("capture is not running")]
    NotRunning,

    #[error("invalid buffer configuration: {0}")]
    InvalidBufferConfig(String),

    #[error("WAV export failed: {0}")]
    WavExport(String),

    #[error("no buffer available")]
    NoBufferAvailable,

    #[error("MP3 encoding failed: {0}")]
    Mp3Encode(String),

    #[error("invalid MP3 bitrate: {0} kbps (allowed: 8, 16, 24, 32, 40, 48, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320)")]
    InvalidBitrate(u16),
}

/// cpal has one error type for every operation, so there is no `From` impl:
/// each caller names the operation that failed.
impl AudioError {
    /// Listing or describing a device, or reading its default config.
    pub(crate) fn device_init(err: cpal::Error) -> Self {
        AudioError::DeviceInit(cpal_error_text(&err))
    }

    /// Building a stream.
    pub(crate) fn stream_build(err: cpal::Error) -> Self {
        AudioError::StreamBuild(cpal_error_text(&err))
    }

    /// Starting a stream that was built.
    pub(crate) fn capture(err: cpal::Error) -> Self {
        AudioError::Capture(cpal_error_text(&err))
    }
}

/// cpal's error text, with Windows result codes in hex. cpal 0.18 writes them
/// in decimal (`os error -2147024891`), but the microphone-permission check and
/// the unsupported-format message look for `0x80070005` and `0x88890008`, which
/// also work when Windows isn't in English.
fn cpal_error_text(err: &cpal::Error) -> String {
    const PREFIX: &str = "(os error -";
    let text = err.to_string();
    let Some(start) = text.rfind(PREFIX) else {
        return text;
    };
    let number_start = start + PREFIX.len() - 1;
    let Some(length) = text[number_start..].find(')') else {
        return text;
    };
    let end = number_start + length;
    match text[number_start..end].parse::<i32>() {
        Ok(code) => format!("{}(0x{code:08X}{}", &text[..start], &text[end..]),
        Err(_) => text,
    }
}

impl From<hound::Error> for AudioError {
    fn from(err: hound::Error) -> Self {
        AudioError::WavExport(err.to_string())
    }
}

impl From<std::io::Error> for AudioError {
    fn from(err: std::io::Error) -> Self {
        AudioError::WavExport(err.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cpal::{Error, ErrorKind};

    fn windows_error(kind: ErrorKind, hresult: u32) -> Error {
        // The shape cpal 0.18's WASAPI backend produces, on a German system.
        Error::with_message(
            kind,
            format!(
                "Failed to initialize audio client: Zugriff verweigert (os error {})",
                hresult as i32
            ),
        )
    }

    #[test]
    fn each_operation_keeps_its_own_variant() {
        let err = || Error::new(ErrorKind::DeviceNotAvailable);
        assert!(matches!(
            AudioError::device_init(err()),
            AudioError::DeviceInit(_)
        ));
        assert!(matches!(
            AudioError::stream_build(err()),
            AudioError::StreamBuild(_)
        ));
        assert!(matches!(AudioError::capture(err()), AudioError::Capture(_)));
    }

    #[test]
    fn windows_result_codes_stay_in_hex() {
        assert_eq!(
            AudioError::stream_build(windows_error(ErrorKind::BackendError, 0x8007_0005))
                .to_string(),
            "failed to build audio stream: Failed to initialize audio client: \
             Zugriff verweigert (0x80070005)"
        );
        let unsupported =
            AudioError::stream_build(windows_error(ErrorKind::UnsupportedConfig, 0x8889_0008));
        assert_eq!(
            crate::manager::mic_open_failure_words(&unsupported),
            Some(crate::manager::MIC_UNSUPPORTED_FORMAT_WORDS)
        );
    }

    #[test]
    fn other_error_text_is_unchanged() {
        for message in [
            "Device disconnected",
            "No such file or directory (os error 2)",
            "odd (os error -",
            "odd (os error -x)",
        ] {
            let err = Error::with_message(ErrorKind::Other, message);
            assert_eq!(cpal_error_text(&err), message);
        }
        let bare = Error::new(ErrorKind::PermissionDenied);
        assert_eq!(cpal_error_text(&bare), bare.to_string());
    }

    /// The real conversion, so a change in how Windows errors are worded
    /// fails here and not in the permission check.
    #[test]
    #[cfg(target_os = "windows")]
    fn a_real_windows_denial_keeps_its_code() {
        let denied = windows::core::Error::from(windows::Win32::Foundation::E_ACCESSDENIED);
        let text = AudioError::stream_build(denied.into()).to_string();
        assert!(text.contains("0x80070005"), "{text}");
    }
}
