pub mod capture;
pub mod device;
pub mod error;
pub mod export;
#[cfg(any(test, feature = "test-support"))]
pub mod fake;
pub mod levels;
pub mod manager;
pub mod mic;
pub mod mixer;
pub mod ring_buffer;
pub(crate) mod stream;
pub mod system;

pub use capture::{BoundedExtraction, BufferPositions, SeparateExtraction};
pub use error::AudioError;
pub use export::SessionWavWriter;
pub use manager::AudioManager;
pub use mixer::MixConfig;
pub use ring_buffer::{AudioRingBuffer, RingBufferInfo, SharedAudioRingBuffer};

/// The actual stream configuration used by a device after negotiation.
#[derive(Debug, Clone, Copy)]
pub struct DeviceStreamConfig {
    pub sample_rate: u32,
    pub channels: u16,
}
