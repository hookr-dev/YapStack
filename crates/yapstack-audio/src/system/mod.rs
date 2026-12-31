pub mod device_watcher;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::StreamConfig;
use tracing::info;
use yapstack_common::types::PermissionStatus;

use crate::error::AudioError;
use crate::ring_buffer::AudioRingBuffer;
use crate::stream::{build_capture_stream, SendStream};
use crate::DeviceStreamConfig;

type Result<T> = std::result::Result<T, AudioError>;

/// Time the PC has been awake. Sleep is left out because the mic buffer doesn't
/// advance during it either, and the two must cover the same stretch.
#[cfg(target_os = "windows")]
fn awake_time() -> std::time::Duration {
    let mut ticks_100ns = 0u64;
    // SAFETY: writes one u64 to a valid pointer; fails only on a null one.
    let _ = unsafe {
        windows::Win32::System::WindowsProgramming::QueryUnbiasedInterruptTime(&mut ticks_100ns)
    };
    std::time::Duration::from_nanos(ticks_100ns * 100)
}

pub struct SystemAudioCapture {
    stream: Option<SendStream>,
    buffer: Option<Arc<AudioRingBuffer>>,
    is_running: bool,
    stream_error: Arc<AtomicBool>,
    /// The output device ID used for the current/last loopback capture.
    last_device_id: Option<String>,
    /// The output device name used for the current/last loopback capture.
    /// Stored on successful start so the default-device-drift watchdog can
    /// compare the currently-bound device against the system default.
    last_device_name: Option<String>,
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fake: Option<Arc<crate::fake::FakeDevices>>,
}

impl SystemAudioCapture {
    pub fn new() -> Self {
        Self {
            stream: None,
            buffer: None,
            is_running: false,
            stream_error: Arc::new(AtomicBool::new(false)),
            last_device_id: None,
            last_device_name: None,
            #[cfg(any(test, feature = "test-support"))]
            fake: None,
        }
    }

    /// System audio capture via cpal loopback is available on macOS 14.2+ and Windows (WASAPI).
    pub fn is_available(&self) -> bool {
        cfg!(any(target_os = "macos", target_os = "windows"))
    }

    /// Queries the default output device's config without starting capture.
    pub fn query_device_config(&self) -> Result<DeviceStreamConfig> {
        #[cfg(any(test, feature = "test-support"))]
        if self.fake.is_some() {
            return Ok(DeviceStreamConfig {
                sample_rate: 48_000,
                channels: 2,
            });
        }
        let host = cpal::default_host();
        let device = host
            .default_output_device()
            .ok_or(AudioError::NoDevicesAvailable)?;
        let supported = device.default_output_config()?;
        Ok(DeviceStreamConfig {
            sample_rate: supported.sample_rate(),
            channels: supported.channels(),
        })
    }

    pub fn start(&mut self, buffer: Arc<AudioRingBuffer>) -> Result<()> {
        if self.is_running {
            return Err(AudioError::AlreadyRunning);
        }

        #[cfg(any(test, feature = "test-support"))]
        if let Some(fake) = &self.fake {
            let id = fake.open(None)?;
            self.is_running = true;
            self.last_device_id = Some(id.clone());
            self.last_device_name = Some(id);
            return Ok(());
        }

        if !self.is_available() {
            return Err(AudioError::PlatformNotSupported);
        }

        let host = cpal::default_host();
        let device = host
            .default_output_device()
            .ok_or(AudioError::NoDevicesAvailable)?;

        let device_name = device
            .description()
            .map(|d| d.name().to_string())
            .unwrap_or_else(|_| "unknown".to_string());

        // Use the output device's default output config for loopback capture.
        let supported = device.default_output_config()?;

        let stream_config = StreamConfig {
            channels: supported.channels(),
            sample_rate: supported.sample_rate(),
            buffer_size: cpal::BufferSize::Default,
        };

        info!(
            "system audio loopback: {}Hz, {}ch (device: {})",
            stream_config.sample_rate, stream_config.channels, device_name
        );

        self.stream_error.store(false, Ordering::Release);
        let stream = build_capture_stream(
            &device,
            &supported,
            &stream_config,
            &buffer,
            "system audio",
            &self.stream_error,
        )?;

        stream.play()?;
        // WASAPI loopback delivers nothing while nothing plays.
        #[cfg(target_os = "windows")]
        buffer.start_silence_fill(awake_time);
        info!(
            "system audio capture started via cpal loopback (device: {})",
            device_name
        );

        self.stream = Some(SendStream::new(stream));
        self.buffer = Some(buffer);
        self.is_running = true;
        // Persist resolved device identity so the default-device watchdog can
        // compare it against the current default output on each health tick.
        self.last_device_id = device.id().ok().map(|id| id.to_string());
        self.last_device_name = Some(device_name);

        Ok(())
    }

    /// Returns the device ID used for the current/last loopback session.
    pub fn last_device_id(&self) -> Option<&str> {
        self.last_device_id.as_deref()
    }

    /// Returns the device name used for the current/last loopback session.
    pub fn last_device_name(&self) -> Option<&str> {
        self.last_device_name.as_deref()
    }

    pub fn stop(&mut self) -> Result<()> {
        if !self.is_running {
            return Ok(());
        }

        if let Some(stream) = self.stream.take() {
            drop(stream);
        }
        if let Some(buffer) = self.buffer.take() {
            buffer.stop_silence_fill();
        }

        self.is_running = false;
        info!("system audio capture stopped");

        Ok(())
    }

    pub fn is_running(&self) -> bool {
        self.is_running
    }

    /// Returns `true` if the cpal error callback has fired (device disconnect, etc.).
    pub fn has_stream_error(&self) -> bool {
        self.stream_error.load(Ordering::Acquire)
    }

    /// Loopback capture uses standard audio permissions, not screen recording.
    pub fn check_permission(&self) -> PermissionStatus {
        if self.is_available() {
            PermissionStatus::Granted
        } else {
            PermissionStatus::Unavailable
        }
    }
}

impl Default for SystemAudioCapture {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_new_system_audio_capture() {
        let capture = SystemAudioCapture::new();
        assert!(!capture.is_running());
        assert!(capture.last_device_name().is_none());
        assert!(capture.last_device_id().is_none());
    }

    #[test]
    fn test_stop_when_not_running() {
        let mut capture = SystemAudioCapture::new();
        assert!(capture.stop().is_ok());
    }

    #[test]
    fn test_availability() {
        let capture = SystemAudioCapture::new();
        #[cfg(any(target_os = "macos", target_os = "windows"))]
        assert!(capture.is_available());
        #[cfg(not(any(target_os = "macos", target_os = "windows")))]
        assert!(!capture.is_available());
    }

    #[test]
    fn test_check_permission() {
        let capture = SystemAudioCapture::new();
        #[cfg(any(target_os = "macos", target_os = "windows"))]
        assert_eq!(capture.check_permission(), PermissionStatus::Granted);
        #[cfg(not(any(target_os = "macos", target_os = "windows")))]
        assert_eq!(capture.check_permission(), PermissionStatus::Unavailable);
    }

    #[test]
    #[ignore] // Requires audio hardware
    fn test_start_stop_capture() {
        let mut capture = SystemAudioCapture::new();
        let buffer = Arc::new(AudioRingBuffer::with_duration(10.0, 48000, 2));

        capture.start(buffer).unwrap();
        assert!(capture.is_running());

        capture.stop().unwrap();
        assert!(!capture.is_running());
    }
}
