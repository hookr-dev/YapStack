# API Reference

Public API of the workspace crates, the Tauri command surface, the client SQLite schema, and the front-end modules. The sync engine, crypto and relay crates are covered by their specifications (`SYNC_SPEC.md`, `CRYPTO_SPEC.md`); their client-facing shapes are in the [Sync](#sync-yapstack-desktop-yapstack-common) section.

---

## yapstack-common

### Audio utilities (`audio.rs`)

```rust
/// Resample mono audio using sinc interpolation (via rubato).
/// Returns Cow::Borrowed when from_rate == to_rate (zero-copy).
/// Logs a warning on resampler failure and returns unresampled audio as fallback.
pub fn resample(samples: &[f32], from_rate: u32, to_rate: u32) -> Cow<'_, [f32]>;

/// Converts interleaved multi-channel audio to mono by averaging channels per frame.
/// Mono input (channels <= 1) borrows the input slice (zero-copy via Cow::Borrowed).
pub fn deinterleave_to_mono(samples: &[f32], channels: u16) -> Cow<'_, [f32]>;
```

### Config (`config.rs`)

```rust
pub const DEFAULT_SAMPLE_RATE: u32 = 16000;

pub struct AudioConfig {
    pub capture_history_seconds: f32,  // default: 180.0
}
```

### Types (`types.rs`)

```rust
// Audio domain types
pub enum AudioSource { Microphone, SystemAudio }
pub enum DeviceType { Input, Output }
pub struct AudioDeviceInfo { pub name: String, pub device_type: DeviceType, pub is_default: bool }
pub struct AudioChunk { pub samples: Vec<f32>, pub sample_rate: u32, pub channels: u16 }

// Capture state
pub enum CaptureState { Idle, Capturing, Error }
pub struct CaptureStatus { pub state, pub mic_active, pub system_audio_active, pub error_message }
pub enum CaptureSource { MicOnly, SystemOnly, Mixed }
pub enum PermissionStatus { Granted, Denied, NotDetermined, Unavailable }

// Transcription segments
pub struct TranscriptSegment {
    pub start_ms: u64,
    pub end_ms: u64,
    pub text: String,
    pub confidence: f32,
    /// Set by the diarization post-pass (Parakeet + Sortformer). `None` when
    /// diarization was not requested or did not run.
    /// Serialised with `skip_serializing_if = "Option::is_none"`.
    pub speaker_id: Option<u8>,
}

/// Which transcription engine the sidecar should instantiate. Parakeet is the
/// only engine (ADR 0005); the enum stays as the extension point.
pub enum EngineKind { Parakeet }
impl EngineKind { pub fn as_str(&self) -> &'static str; }  // "parakeet"

// Sidecar IPC protocol (tagged JSON unions)
pub enum SidecarRequest {
    Transcribe {
        id: u64,
        audio_path: PathBuf,
        language: Option<String>,
        diarization: bool,                // honored when the sidecar has --sortformer-model
    },
    LoadModel { id: u64, model_path: PathBuf },
    Shutdown,
}

pub enum SidecarResponse {
    Transcription { id: u64, text: String, segments: Vec<TranscriptSegment>, duration_ms: u64 },
    ModelLoaded { id: u64 },
    Error { id: u64, message: String },
    Progress { id: u64, percent: f32 },
}
```

### Engine catalogue (`engines.rs`)

Source of truth for engine capabilities + supported languages, used by both sidecar validation and the Tauri layer (which exposes it to the frontend via `get_engine_catalogue`).

```rust
pub struct EngineDescriptor {
    pub kind: EngineKind,
    pub display_name: &'static str,
    /// BCP-47 / ISO-639-1 codes. First entry is the engine's primary language.
    pub languages: &'static [&'static str],
    pub supports_diarization: bool,
}

impl EngineDescriptor {
    pub fn supports_language(&self, code: &str) -> bool;
}

pub fn engine_catalogue() -> &'static [EngineDescriptor];
pub fn descriptor(kind: EngineKind) -> &'static EngineDescriptor;
```

The catalogue has one entry: Parakeet TDT v3, with 25 European codes.

---

## yapstack-audio

### Re-exports (`lib.rs`)

```rust
pub use capture::{BoundedExtraction, BufferPositions, SeparateExtraction};
pub use error::AudioError;
pub use export::SessionWavWriter;
pub use manager::AudioManager;
pub use mixer::MixConfig;
pub use ring_buffer::{AudioRangeSnapshot, AudioRingBuffer, RingBufferInfo, SharedAudioRingBuffer};

/// The actual stream configuration used by a device after negotiation.
pub struct DeviceStreamConfig {
    pub sample_rate: u32,
    pub channels: u16,
}
```

### AudioRingBuffer (`ring_buffer.rs`)

```rust
pub type SharedAudioRingBuffer = Arc<AudioRingBuffer>;

pub struct AudioRingBuffer { /* UnsafeCell<Box<[f32]>>, AtomicUsize write_pos, ... */ }

impl AudioRingBuffer {
    // Construction
    pub fn new(capacity: usize, sample_rate: u32, channels: u16) -> Self;
    pub fn with_duration(duration_seconds: f32, sample_rate: u32, channels: u16) -> Self;

    // Properties
    pub fn capacity(&self) -> usize;
    pub fn sample_rate(&self) -> u32;
    pub fn channels(&self) -> u16;
    pub fn samples_written(&self) -> usize;  // monotonic counter, Acquire ordering
    pub fn info(&self) -> RingBufferInfo;

    // Producer API (zero-alloc, non-blocking — safe for audio callbacks)
    // Each returns the position of the first sample written.
    pub fn write(&self, data: &[f32]) -> usize;
    pub fn write_i16(&self, data: &[i16]) -> usize;   // converts via stack scratch buffer
    pub fn write_u16(&self, data: &[u16]) -> usize;   // converts via stack scratch buffer

    // Consumer API (allocates Vec<f32>)
    pub fn snapshot(&self, duration_seconds: f32) -> Vec<f32>;
    pub fn snapshot_samples(&self, num_samples: usize) -> Vec<f32>;
    pub fn snapshot_all(&self) -> Vec<f32>;
    pub fn snapshot_since(&self, since_pos: usize) -> Vec<f32>;  // clamped to capacity
    pub fn snapshot_range(&self, from_pos: usize, until_pos: usize) -> AudioRangeSnapshot;  // bounded, reports overrun

    // When the held audio was captured, for matching_stretch()
    pub fn capture_times(&self) -> CaptureTimes;

    // Energy (zero-allocation RMS computation directly on ring buffer)
    pub fn rms_energy_since(&self, since_pos: usize, max_samples: usize) -> Option<f32>;

    // Reset (only when no concurrent writer)
    pub fn reset(&self);
}

pub struct RingBufferInfo {
    pub capacity_samples: usize,
    pub samples_written: usize,
    pub available_samples: usize,
    pub capacity_seconds: f32,
    pub available_seconds: f32,
    pub sample_rate: u32,
    pub channels: u16,
}

pub struct AudioRangeSnapshot {
    pub samples: Vec<f32>,
    pub start_pos: usize,
    pub end_pos: usize,
    pub overrun: bool,
}
```

### Capture times (`capture_times.rs`)

`matching_stretch(from, range, to)` takes two buffers' `capture_times()` and returns the positions, on whole frames, that `to` captured while `from` captured `range`, with how far off the timestamps' jitter may put them. It returns `NoMatch::Interrupted` when the stretch crosses a gap, restart or clock jump, and `NoMatch::NoTimes` when either side has no usable times for it. Delays the device doesn't report are not in the uncertainty.

### Echo estimate (`echo_estimate.rs`)

`check_for_echo(mic, mic_rate, system)` takes mono samples of the same stretch of time and says whether the system audio is in the mic, how late and how loud. Offline only: it allocates and runs FFTs. `MicInSystemAudio` means the system track carries the user's own voice, so the mic must be left alone. `NoneDetected` doesn't prove there is no echo.

### AudioManager (`manager.rs`)

```rust
pub struct AudioManager { /* config, mic, system, state, buffers, session_mark */ }

impl AudioManager {
    // Construction
    pub fn new() -> Self;
    pub fn with_config(config: AudioConfig) -> Self;

    // Capture lifecycle
    pub fn start_capture(&mut self, source: CaptureSource, mic_device_id: Option<&str>) -> Result<()>;
    pub fn start_mic(&mut self, device_name: Option<&str>) -> Result<()>;
    pub fn start_system_audio(&mut self) -> Result<()>;
    pub fn start_all(&mut self, mic_device_id: Option<&str>) -> Result<()>;
    pub fn stop_all(&mut self) -> Result<()>;

    // Status
    pub fn status(&self) -> CaptureStatus;
    pub fn check_system_audio_permission(&self) -> PermissionStatus;

    // Snapshots (returns None if buffer not initialized)
    pub fn snapshot_mic(&self, duration_seconds: f32) -> Option<Vec<f32>>;
    pub fn snapshot_system(&self, duration_seconds: f32) -> Option<Vec<f32>>;
    pub fn snapshot_mic_all(&self) -> Option<Vec<f32>>;
    pub fn snapshot_system_all(&self) -> Option<Vec<f32>>;
    pub fn mic_buffer_info(&self) -> Option<RingBufferInfo>;
    pub fn system_buffer_info(&self) -> Option<RingBufferInfo>;

    // Buffer access
    pub fn mic_buffer(&self) -> Option<&SharedAudioRingBuffer>;
    pub fn system_buffer(&self) -> Option<&SharedAudioRingBuffer>;

    // Position-based extraction (the only capture API; production capture goes
    // through `start_live_transcription`'s ring-buffer-driven loop).
    pub fn buffer_positions(&self) -> BufferPositions;  // current write positions for both buffers
    pub fn mic_write_pos(&self) -> usize;   // current mic buffer write position (0 if no buffer)
    pub fn system_write_pos(&self) -> usize; // current system buffer write position (0 if no buffer)
    pub fn output_sample_rate_for(&self, source: CaptureSource) -> u32;
    pub fn extract_since(&self, positions: &BufferPositions, source: CaptureSource, mix_config: Option<&MixConfig>) -> Option<(Vec<f32>, u32, BufferPositions)>;
    pub fn extract_since_until(&self, positions: &BufferPositions, limits: &BufferPositions, source: CaptureSource, mix_config: Option<&MixConfig>) -> Option<BoundedExtraction>;  // bounded to stop_positions, reports overrun
    pub fn extract_sources_since(&self, positions: &BufferPositions) -> Option<SeparateExtraction>;  // per-source extraction (no mixing)
    pub fn peek_energy_rms(&self, positions: &BufferPositions, duration_secs: f32) -> (Option<f32>, Option<f32>);  // zero-alloc RMS via ring_buffer.rms_energy_since()

    // Stream health
    pub fn mic_has_stream_error(&self) -> bool;      // delegates to MicrophoneCapture
    pub fn system_has_stream_error(&self) -> bool;   // delegates to SystemAudioCapture

    // Stream restart (reuses existing ring buffer — no audio data lost)
    pub fn restart_mic(&mut self, device_name: Option<&str>) -> Result<()>;
    pub fn restart_system_audio(&mut self) -> Result<()>;

    // Config
    pub fn set_config(&mut self, config: AudioConfig);
    pub fn config(&self) -> &AudioConfig;
    pub fn clear_buffers(&mut self);
}
```

### Device (`device.rs`)

```rust
pub fn list_input_devices() -> Result<Vec<AudioDeviceInfo>>;
pub fn list_output_devices() -> Result<Vec<AudioDeviceInfo>>;
pub fn list_all_devices() -> Result<Vec<AudioDeviceInfo>>;
pub fn default_input_device() -> Result<AudioDeviceInfo>;
pub(crate) fn resolve_input_device(name: Option<&str>) -> Result<cpal::Device>;
```

### Microphone (`mic.rs`)

```rust
pub struct MicrophoneCapture { /* stream, is_running, stream_error */ }

impl MicrophoneCapture {
    pub fn new() -> Self;
    pub fn query_device_config(device_name: Option<&str>) -> Result<DeviceStreamConfig>;  // static, no capture
    pub fn start(&mut self, device_name: Option<&str>, buffer: Arc<AudioRingBuffer>) -> Result<()>;
    pub fn stop(&mut self) -> Result<()>;
    pub fn is_running(&self) -> bool;
    pub fn has_stream_error(&self) -> bool;  // true if cpal error callback fired
}
```

### System Audio (`system/mod.rs`)

```rust
pub struct SystemAudioCapture { /* stream, is_running, stream_error */ }

impl SystemAudioCapture {
    pub fn new() -> Self;
    pub fn query_device_config() -> Result<DeviceStreamConfig>;  // static, no capture
    pub fn start(&mut self, buffer: Arc<AudioRingBuffer>) -> Result<()>;
    pub fn stop(&mut self) -> Result<()>;
    pub fn is_available(&self) -> bool;  // true on macOS
    pub fn is_running(&self) -> bool;
    pub fn check_permission(&self) -> PermissionStatus;
    pub fn has_stream_error(&self) -> bool;  // true if cpal error callback fired
}
```

### Mixer (`mixer.rs`)

```rust
pub struct MixConfig {
    pub mic_gain: f32,      // 0.0-1.0, default 0.5
    pub system_gain: f32,   // 0.0-1.0, default 0.5
    pub normalize: bool,    // default true
}

pub(crate) fn deinterleave_to_mono(samples: &[f32], channels: u16) -> Vec<f32>;  // delegates to yapstack_common::audio
pub fn mix_to_mono(mic: &[f32], system: &[f32], config: &MixConfig) -> Vec<f32>;  // both inputs must already be mono
pub fn apply_gain(samples: &[f32], gain: f32) -> Vec<f32>;
pub fn normalize_in_place(samples: &mut [f32]) -> f32;  // returns scaling factor
```

Note: The canonical `deinterleave_to_mono` is in `yapstack_common::audio`. The mixer version is `pub(crate)` and delegates to it.

### Export (`export.rs`)

```rust
pub fn write_wav(samples: &[f32], sample_rate: u32, channels: u16, path: &Path) -> Result<()>;
pub fn write_wav_to_temp(samples: &[f32], sample_rate: u32, channels: u16) -> Result<PathBuf>;
// Output: 16-bit signed PCM. f32 clamped to [-1.0, 1.0] before i16 conversion.
// Temp files use prefix "yapstack_capture_", suffix ".wav", persisted (caller must clean up).

/// Incremental streaming WAV writer for long sessions.
pub struct SessionWavWriter { /* WavWriter<BufWriter<File>>, path, sample_rate, samples_written, header_due_at_sample */ }

impl SessionWavWriter {
    pub fn new(path: PathBuf, sample_rate: u32) -> Result<Self>;  // mono 16-bit PCM
    pub fn write_samples(&mut self, samples: &[f32]) -> Result<()>;  // append f32→i16; keeps the header's length within seconds of the audio
    pub fn finalize(self) -> Result<(PathBuf, f32)>;  // flush + update header, returns (path, duration_seconds)
    pub fn duration_seconds(&self) -> f32;
}
```

### Capture Types (`capture.rs`)

```rust
/// Lightweight cursor tracking for both ring buffers. Used by live
/// transcription to track read positions across polls.
pub struct BufferPositions {  // Default
    pub mic_pos: usize,
    pub system_pos: usize,
}

/// Per-source extraction from both ring buffers (no mixing).
pub struct SeparateExtraction {
    pub mic: Option<(Vec<f32>, u32)>,      // (mono_samples, sample_rate)
    pub system: Option<(Vec<f32>, u32)>,   // (mono_samples, sample_rate)
    pub new_positions: BufferPositions,
}

/// Stop-safe bounded extraction result. Samples never include audio written
/// after the supplied limit positions.
pub struct BoundedExtraction {
    pub samples: Vec<f32>,
    pub sample_rate: u32,
    pub new_positions: BufferPositions,
    pub overrun: bool,
}
```

### AudioError (`error.rs`)

```rust
pub enum AudioError {
    DeviceInit(String),
    Capture(String),
    UnsupportedFormat(String),
    NoDevicesAvailable,
    DeviceNotFound(String),
    StreamBuild(String),
    PermissionDenied(String),
    PlatformNotSupported,
    AlreadyRunning,
    NotRunning,
    InvalidBufferConfig(String),
    WavExport(String),
    NoBufferAvailable,
    Mp3Encode(String),
    InvalidBitrate(u16),
}
// From impls: cpal errors, hound::Error, std::io::Error
```

---

## yapstack-transcription

### Re-exports (`lib.rs`)

```rust
pub use client::{EngineInfo, TranscriptionClient, TranscriptionResult};
pub use error::TranscriptionError;
pub use model::{ModelManager, ParakeetVariant, SortformerVariant};
```

### ModelManager (`model.rs`)

Manages **two** model families: Parakeet TDT (multi-file ONNX bundle in a per-variant subdirectory) and Sortformer (single ONNX file for diarization). Both download from HuggingFace through a `.download` temp file that is renamed into place. Parakeet files are pinned to a fixed HuggingFace revision and checked against their SHA-256; availability means the files exist. A concurrent second download of the same variant (or the Sortformer file) returns `TranscriptionError::DownloadInProgress`. At startup `remove_unused_model_files` deletes what earlier releases left in `models/` that no current model reads (ADR 0005 amendment). The CoreML variant's files sit inside `.mlmodelc` bundle directories, which a download creates. On Apple silicon the frontend's `autoSetup` deletes the int8 bundle only after the CoreML variant has loaded and warmed up once; a failed CoreML download, checksum or load keeps int8 running and shows a warning (ADR 0008).

```rust
pub enum ParakeetVariant { TdtV3Int8, TdtV3CoreMl } // same model: int8 ONNX, or CoreML (ADR 0008)
pub enum SortformerVariant { V2_1 }               // up to 4 speakers

impl ParakeetVariant {
    pub fn recommended_for_host() -> Self;                                     // TdtV3CoreMl on Apple silicon, else TdtV3Int8
    pub fn dir_name(&self) -> &'static str;                                    // "parakeet-tdt-v3-int8" / "parakeet-tdt-v3-coreml"
    pub fn files(&self) -> &'static [ModelFile];                               // name (may contain '/'), pinned url, bytes, sha256
    pub fn approximate_size_bytes(&self) -> u64;
    pub fn display_name(&self) -> &'static str;                                // "Parakeet TDT v3 · CPU/GPU" / "· Neural Engine"
    pub fn all() -> &'static [ParakeetVariant];                                // TdtV3CoreMl only on Apple silicon
}
impl SortformerVariant { /* filename, download_url, approximate_size_bytes, display_name */ }

pub struct ModelManager { /* models_dir: PathBuf */ }

impl ModelManager {
    pub fn new(app_data_dir: PathBuf) -> Self;        // stored in app_data_dir/models/
    pub fn models_dir(&self) -> &Path;

    // ---- Unused files: ggml-{tiny,base,small,medium}.bin, ggml-silero-v6.2.0.bin,
    //      parakeet-tdt-v3/ (fp32 bundle), parakeet-tdt-v3-int8/nemo128.onnx ----
    pub fn remove_unused_model_files(&self);   // run once at startup; logs each removal, a failure is a warning

    // ---- Parakeet (multi-file ONNX bundle in models_dir/parakeet-<variant>/) ----
    pub fn parakeet_model_dir(&self, variant: ParakeetVariant) -> PathBuf;
    pub fn parakeet_is_available(&self, variant: ParakeetVariant) -> bool;     // all required files present
    pub async fn download_parakeet(&self, variant: ParakeetVariant, on_progress: impl Fn(f32) + Send + Sync) -> Result<PathBuf>;
    pub async fn ensure_parakeet(&self, variant: ParakeetVariant) -> Result<PathBuf>;
    pub async fn delete_parakeet(&self, variant: ParakeetVariant) -> Result<()>;

    // ---- Sortformer (speaker diarization) ----
    pub fn sortformer_model_path(&self, variant: SortformerVariant) -> Option<PathBuf>;
    pub async fn download_sortformer(&self, variant: SortformerVariant, on_progress: impl Fn(f32) + Send) -> Result<PathBuf>;
    pub async fn ensure_sortformer(&self, variant: SortformerVariant) -> Result<PathBuf>;
    pub async fn delete_sortformer(&self, variant: SortformerVariant) -> Result<()>;
}
```

### TranscriptionClient (`client.rs`)

Engine-agnostic JSON-line IPC client for the sidecar. Spawns the sidecar with `--engine parakeet` and forwards the optional `--sortformer-model` flag.

```rust
pub struct TranscriptionResult {
    pub text: String,
    pub segments: Vec<TranscriptSegment>,  // includes speaker_id when diarization was on
    pub duration_ms: u64,
}

pub struct TranscriptionClient { /* stdin, response_rx, next_id, _child, engine, paths */ }

impl TranscriptionClient {
    pub async fn spawn(
        sidecar_path: &Path,
        engine: EngineKind,
        model_path: &Path,
        sortformer_model_path: Option<&Path>,    // enables per-call diarization
    ) -> Result<Self>;

    pub fn engine(&self) -> EngineKind;          // read-only after construction

    pub async fn transcribe(&self, audio_path: &Path, language: Option<&str>) -> Result<TranscriptionResult>;  // diarization off
    pub async fn transcribe_with(&self, audio_path: &Path, language: Option<&str>, diarization: bool) -> Result<TranscriptionResult>;
    pub async fn load_model(&mut self, model_path: &Path) -> Result<()>;
    pub async fn shutdown(&mut self) -> Result<()>;
    pub fn is_running(&self) -> bool;
    pub async fn respawn(&mut self) -> Result<()>; // re-spawns sidecar preserving engine + all paths + next_id
}
// Timeouts: transcribe = 300s, load_model = 60s
```

### TranscriptionError (`error.rs`)

```rust
pub enum TranscriptionError {
    ModelNotFound(String),
    TranscriptionFailed(String),
    InvalidInput(String),
    DownloadFailed(String),
    SidecarError(String),
    SidecarNotRunning,
    Timeout(u64),
    Io(#[from] std::io::Error),
    Json(#[from] serde_json::Error),
    Http(#[from] reqwest::Error),
}
```

---

## yapstack-transcription-sidecar

Binary. No public API. Communicates via JSON-line IPC.

**CLI**:
```
yapstack-transcription-sidecar
    [--engine parakeet]                         # default: parakeet; any other value exits with code 2
    [--model /path/to/model/dir]                # Parakeet model dir
    [--sortformer-model /path/to/sortformer.onnx]  # enables per-call diarization
```

**Env vars**:
- `YAPSTACK_PARAKEET_ACCEL=auto|cpu|webgpu` — selects the ORT execution provider for Parakeet (`auto` = WebGPU for fully placed graphs such as fp32; the default int8 bundle runs on CPU on macOS and on WebGPU on Windows; EP-init failure falls back to CPU, logged)
- `YAPSTACK_PARAKEET_THREADS=N` — ORT intra-op thread count for Parakeet (N >= 1). Default: physical cores capped at 8 (4 when the core count is unknown). Threads never spin.
- `RUST_LOG` — standard tracing override; default is `info,yapstack_transcription_sidecar=debug`

**Feature flags**:
- `parakeet` — Parakeet TDT via parakeet-rs + ORT (also enables Sortformer diarization)
- `webgpu` — Adds the ORT-WebGPU execution provider for Parakeet (Metal under the hood on macOS)
- Default features = `["parakeet"]`

A `--no-default-features` build has no engine compiled in; every IPC request returns `no transcription engine compiled in`.

**Internal architecture**: `engines/mod.rs` defines a `TranscriptionBackend` trait + shared text-cleanup helpers. The one concrete impl is `engines/parakeet.rs` (ParakeetTDT + Sortformer post-pass + ORT EP selection: Auto policy or env var). `main.rs` is a thin IPC dispatcher that picks one backend at startup and forwards every request through the trait.

**Audio preprocessing**: `engines::read_wav_as_mono_16k()` loads the WAV, downmixes via `yapstack_common::audio::deinterleave_to_mono()`, and resamples to 16 kHz via `yapstack_common::audio::resample()`.

**Hallucination filtering** (`should_include_segment(text, confidence) -> bool`):
```rust
// Filters out (in order):
// 1. Empty text, text with no alphanumerics, or bracketed tokens ([BLANK_AUDIO], [MUSIC], etc.)
// 2. Excessive repetition (6+ consecutive identical words or a repeated phrase),
//    only when confidence < 0.7
//    - Direct check, then punctuation-normalized check via normalize_for_repetition()
// 3. Low confidence: confidence < 0.4
// 4. yapstack_common::hallucination::is_always_reject(text): canned outros
//    ("thanks for watching", "please subscribe", ...) at any confidence
// 5. yapstack_common::hallucination::is_marginal_reject(text) at confidence < 0.6:
//    short fillers ("yeah", "um", "thank you", "bye", ...)
// Repetition hits logged at info! level for debugging.
```

---

## Tauri Commands (yapstack-desktop)

### Command Error Type
```rust
/// Unified error type for all Tauri commands. Serializes to { "kind": "...", "message": "..." }.
pub enum CommandError {
    Audio { message: String },
    Transcription { message: String },
    NotInitialized { message: String },
    InvalidInput { message: String },
    NotFound { message: String },
    Internal { message: String },
}
// From impls: AudioError, TranscriptionError, std::io::Error
```

### Managed State

Five managed states. The Tauri-facing names (rather than full type definitions) appear here; field shapes live with the Rust types and rotate freely without a doc change.

- `AudioManagerState` — audio capture lifecycle, ring buffers, capture-source tracking.
- `ModelManagerState` — Parakeet / Sortformer model download + path resolution, and legacy model file cleanup.
- `TranscriptionSchedulerState` — single source of truth for engine initialization. Wraps an `Option<InitializedEngine>` carrying the active `EngineConfig` and the long-lived `Arc<TranscriptionScheduler>`. The scheduler owns the sole `Arc<TranscriptionClient>` for the engine's lifetime; both runtimes clone it from here.
- `LiveTranscriptionState` — two named slots (`session`, `dictation`), each carrying explicit `Idle | Starting | Running | Stopping` lifecycle. See ARCHITECTURE.md § "Live Transcription" and the rustdoc on `RuntimeSlot` / `LiveTranscriptionSlots`.
- `DictationOwnsMicState` — mic-ownership window list (open + closed `[start, end)` intervals). See GLOSSARY.md "Mic-ownership window" and the rustdoc on `DictationOwnsMic` for the contract.

### Audio Commands (`commands/audio.rs`)
| Command | Args | Returns |
|---------|------|---------|
| `list_audio_devices` | — | `Vec<AudioDeviceInfoDto>` |
| `get_default_input_device` | — | `AudioDeviceInfoDto` |
| `start_capture` | `mic_device_id?, capture_source, capture_history_seconds?` | `()` |
| `stop_capture` | — | `()` |
| `get_capture_status` | — | `CaptureStatusDto` |
| `check_system_audio_permission` | — | `PermissionStatusDto` |
| `get_buffer_info` | — | `BufferStatusDto` |
| `peek_capture_energy` | `window_secs: f32` (must be finite > 0; `InvalidInput` otherwise) | `{ mic_rms, system_rms }` (live RMS over the last `window_secs`, used by the recording beacon) |

### Permission Commands (`commands/permissions.rs`)
| Command | Args | Returns |
|---------|------|---------|
| `check_screen_capture_permission` | — | `ScreenCapturePermissionDto` |
| `request_screen_capture_permission` | — | `ScreenCapturePermissionDto` |
| `check_microphone_permission` | — | `PermissionStatusDto` |
| `check_accessibility_permission` | — | `PermissionStatusDto` |
| `check_automation_permission` | — | `PermissionStatusDto` |
| `open_privacy_settings` | `pane: PrivacyPane` | `()` |

Every `check_*` reads status without prompting; only `request_screen_capture_permission` shows an OS prompt. macOS reports Accessibility and Screen Recording only as trusted or not, so "not trusted" comes back as `NotDetermined`. Windows has no non-prompting mic check, so `check_microphone_permission` there reports `Denied` from the last capture error when WASAPI refused the device (`E_ACCESSDENIED`, the privacy switch). Automation is checked against System Events, which macOS paste drives through `osascript`. `open_privacy_settings` opens the exact privacy pane on macOS and `ms-settings:privacy-microphone` on Windows, and returns `InvalidInput` for a pane the platform has no page for. Platforms without a check return `Unavailable`.

### Capture Commands (`commands/capture.rs`)
| Command | Args | Returns |
|---------|------|---------|
| `delete_session_wav` | `session_id, audio_save_location?` | `()` |
| `delete_audio_files` | `files: Vec<RecordingFile>` (`{ owner_id, path }`) | `Vec<String>`, the path of every recording that wasn't deleted |

`delete_session_wav` is the legacy session-glob cleanup path used by `clearAllSessions` and for sessions that pre-date the v15 `session_audio_parts` migration. Real per-part cleanup goes through `delete_audio_files`.

The session lifecycle (start, finalize, export) is owned by `start_live_transcription` / `stop_live_transcription` — there is no separate "instant capture" or `start_session` / `end_session` Tauri surface anymore. Audio finalization is driven by the live loop's streaming `SessionWavWriter` and the `session-part-ready` event; `session_audio_parts` is the durable source of truth.

`delete_audio_files` deletes a file only if it is directly in a `TrustedAudioDirs` folder and named after `owner_id`, the session or dictation it belongs to. A path that leads to no recording here is skipped, because the note was recorded elsewhere. The result lists every recording left behind, and the app says so. A dictation whose audio is left behind stays in the history, so deleting can be tried again.

### Transcription Commands (`commands/transcription.rs`)
| Command | Args | Returns |
|---------|------|---------|
| `init_transcription_client` | `engine, parakeet_variant?, enable_diarization` | `()` |
| `shutdown_transcription_client` | — | `()` |
| `get_transcription_status` | — | `TranscriptionStatusDto { initialized: bool }` |
| `get_engine_catalogue` | — | `Vec<EngineDescriptorDto { kind, display_name, languages, supports_diarization }>` (one entry: Parakeet) |
| `get_parakeet_models` | — | `Vec<ParakeetModelInfoDto>` |
| `download_parakeet_model` | `variant: ParakeetVariantDto` | `String` (dir path) |
| `delete_parakeet_model` | `variant: ParakeetVariantDto` | `()` |
| `get_sortformer_status` | — | `SortformerModelInfoDto` |
| `download_sortformer_model` | `variant: SortformerVariantDto` | `String` (path) |
| `delete_sortformer_model` | `variant: SortformerVariantDto` | `()` |

`init_transcription_client` validates that the requested engine's model is on disk (returns `NotFound` otherwise — frontend should call the appropriate `download_*` first), optionally calls `ensure_sortformer` when `enable_diarization=true`, then spawns the sidecar with the engine + paths (`TranscriptionClient::spawn_loaded`, which waits out the startup model load and warm-up; a sidecar that exits or doesn't answer within the load budget fails the command) and constructs the long-lived `TranscriptionScheduler`.

Re-init semantics are precise:
- If the engine is uninitialized: build client + scheduler, OK.
- If already initialized with a *matching* `EngineConfig` (engine kind + Parakeet variant + diarization): return OK (idempotent — covers HMR remounts).
- If already initialized with a *different* config: return `InvalidInput` with "engine already initialized; call shutdown_transcription_client first". Engine swap is an explicit two-step operation; there is no implicit drain.

`shutdown_transcription_client` refuses with `InvalidInput` if any runtime slot is non-`Idle`; otherwise calls `scheduler.shutdown_client()` to drain the worker, take the client, and call `client.shutdown().await`.

All `download_*` commands emit `"model-download-progress"` events to the window with `{ percent: f32, kind: "parakeet" | "sortformer", variant }`.

### Live Transcription Commands (`commands/live_transcription.rs`)
| Command | Args | Returns |
|---------|------|---------|
| `start_live_transcription` | `config: LiveTranscriptionConfig` | `LiveTranscriptionStartResult` |
| `stop_live_transcription` | `kind?: LiveSourceKind` | `()` |
| `get_live_transcription_status` | `kind?: LiveSourceKind` | `LiveTranscriptionStatus` |

`start_live_transcription` accepts a `source_kind: LiveSourceKind` field on `LiveTranscriptionConfig` (defaults to `Session` for legacy callers; the dictation hook passes `Dictation` explicitly). The command rejects if the target slot is non-`Idle` — both "already running" and "previous run still finalizing" cases. For `Dictation` runtimes it additionally enforces the boundary invariants `source == MicOnly`, `backfill_seconds == 0`, `persist_audio_part == false`; any deviation is an `InvalidInput`.

`stop_live_transcription` and `get_live_transcription_status` take an `Option<LiveSourceKind>`; `None` defaults to `Session`. Tauri/Specta cannot fill a missing invoke arg from a Rust default, so the parameter is required to be `Option<>` rather than defaulted at the type level — TS callers must pass `"session"` or `"dictation"` literally.

Emits `"live-transcription-segment"` events with `LiveSegmentEvent` (full shape: see `commands/live_transcription.rs`). Two routing fields, with strictly distinct meanings:
- `source_kind: "session" | "dictation"` — *routing identity*. Frontend listeners filter on this to decide which UI surface owns the event. The session segment store skips `dictation` events; the dictation hook accepts only `dictation` events with a matching synthetic `session_id`.
- `origin: "live" | "backfill" | "final_flush"` — *priority class* set by the scheduler at emit time. Tells the frontend which queue lane the chunk came from. **Never route on `origin`**: a dictation runtime's stop-time chunks are legitimately `final_flush`. See PRINCIPLES.md § "Routing identity is not priority class".

Other contract points on `LiveSegmentEvent`: `session_id` mirrors `LiveTranscriptionConfig.session_id` so multi-session listeners can route without stale-state guards. `LiveTranscriptionConfig.diarization` (optional, default false) is honored only when the sidecar was spawned with a Sortformer model. Each `TranscriptSegmentDto` in `segments` carries `speaker_id: number | null`.

`stop_live_transcription` snapshots `AudioManager::buffer_positions()` plus a short tail grace into a `StopRequest` for the targeted slot. After that point, the targeted live loop skips normal VAD polling, idle cursor advancement, stream-health restarts, and unbounded WAV flushing. Final live chunks and the session WAV tail are read only up to that bounded stop position; later samples are ignored for the stopped runtime. The other slot's runtime (e.g. a session running while a dictation stops) is unaffected.

`LiveTranscriptionStatus` includes `lag_seconds`, `live_drain_backlog_chunks`, `live_drain_backlog_seconds`, `source_kind`, and `speech_outcome`. The `source_kind` is load-bearing for the frontend's two-prong filter: status events without it would let a dictation `Stopped` flip the session UI's phase machine. The backlog fields signal that live audio is being preserved and drained because inference fell behind real time. `speech_outcome` is set on `Stopped` only. `no_speech`: the speech detector checked all of the audio, no frame scored 0.1 or more, and nothing was sent to the engine. `heard`: a frame scored 0.1 or more or a chunk was sent, and nothing failed. That cutoff is lower than the 0.5 that starts a chunk, so faint speech is kept even when it isn't transcribed; the engine can still have returned no text for real words. `incomplete`: some audio couldn't be checked, or a chunk failed, timed out or was cancelled. Treat `null` as `incomplete`. `LiveTranscriptionPressureEvent` also carries `drain_backlog_seconds` per chunk.

Emits `"backfill-complete"` event (empty payload) when backfill processing finishes for a `Session` runtime. Suppressed for `Dictation` runtimes — dictation has `backfill_seconds == 0` so the event is meaningless, and emitting would clobber session backfill UI state when both runtimes are concurrent.

Emits `"session-part-ready"` event with `SessionPartReadyEvent { session_id, part_index, file_path, format: AudioExportFormatDto ("wav" \| "mp3"), duration_seconds, sample_rate }` when the streaming part is finalized after the loop exits. When `LiveTranscriptionConfig.persist_audio_part` is true (the default — actual sessions), a `session_audio_parts` row is inserted from Rust *before* this event fires, so the DB stays the durable source of truth even if the listener is gone. When the flag is false (dictation), the row insert is skipped — dictation owns its audio path on `dictation_history` instead, and the synthetic `session_id` has no `sessions.id` to FK against.

Emits `"session-wav-error"` event with `SessionWavErrorEvent { session_id, message }` when an empty recording is detected (0 samples written) or a finalize error occurs. The empty WAV file is deleted in this path.

Emits `"stream-health"` events with `StreamHealthEvent { source: AudioSourceLabel, status: String, message: String }` when a stream error or stall is detected and restart is attempted. Status values: `"restarted"`, `"restart_failed"`, `"restart_abandoned"`.

Emits `"live-transcription-warning"` event with `{ message, source_kind, session_id }` when the sidecar is auto-restarted mid-session after a transcription failure (transient); the loop continues.

**`LiveTranscriptionConfig`** field-level shape is the source-of-truth on the Rust struct. Notable fields the frontend touches:
- `source_kind: LiveSourceKind` (default `Session`) — routing identity; the dictation hook passes `Dictation` explicitly. Drives every downstream filter.
- `backfill_seconds` (default 0), `source`, `mix_config?`, `language?`. Chunking is not configurable: the Parakeet profile is fixed (500 ms silence, 10 s max chunk, 100 ms poll, 250 ms pre-roll). A chunk ended for length is cut at the quietest Silero frame in the 2 s before the cap, not on the cap.
- `session_id?` enables streaming session audio recording into a new part.
- `persist_audio_part?: bool` (default `true`; `false` for dictation so finalize skips the `session_audio_parts` insert that would FK-orphan against the synthetic id).
- `audio_save_location?`, `audio_export_format?: "wav" | "mp3"` (default `"mp3"`), `mp3_bitrate?` (kbps, validated against the LAME-supported set; default 64).
- `diarization?`.
- `resume?: ResumeConfig` (prior cumulative duration → `session_offset_base_seconds`, next `part_index`).

For `source_kind: Dictation`, the boundary validator additionally requires `source == MicOnly`, `backfill_seconds == 0`, `persist_audio_part == false` (rejected with `InvalidInput` otherwise — failing fast beats letting an inconsistent dictation runtime emit segments into session storage paths).

**`LiveTranscriptionPhase`**: `Running`, `Stopped`, `Error`.

**Internal types** (not exported via Tauri): `TranscriptionContext`, `SessionWavState`, `SourceVadState`, `VadAction`, `ChunkResult`, `SegmentOrigin`, `RuntimeSlot`, `LiveTranscriptionSlots`, `MicOwnershipGuard`. Field-level shape lives with the rustdoc on each definition — see `commands/live_transcription.rs` for the source of truth. Two notes:
- `TranscriptionContext` holds `Arc<TranscriptionScheduler>` cloned from `TranscriptionSchedulerState` (replacing the prior per-session client + round-trip to `TranscriptionClientState`). Multiple runtimes hold cloned contexts that share the same scheduler.
- `SegmentOrigin` is the IPC mirror of `JobOrigin`. Maps `JobOrigin::Dictation → SegmentOrigin::Live` deliberately: a dictation runtime's mic chunks are tagged `JobOrigin::Dictation` for *queue priority*, but `origin` is the segment's priority class — frontends route by `source_kind`, never by `origin`. There is no `SegmentOrigin::Dictation` for that exact reason.

### Transcription Scheduler (`commands/transcription_scheduler.rs`)

Internal module — not exported via Tauri. See ARCHITECTURE.md § "Transcription Scheduler" for the design rationale, and the rustdoc on `TranscriptionScheduler` / `JobRequest` / `JobOutcome` / `SchedulerError` / `BusyKind` for current type shapes. The behavioural contract:

- **Long-lived singleton.** Constructed once at engine init by `init_transcription_client`, stored in `TranscriptionSchedulerState`, owns the sole `Arc<TranscriptionClient>` for the engine's full lifetime. Multiple runtimes (one session + one dictation) clone `Arc<Scheduler>` and submit into the same single worker.
- **Four priority tiers**: `FinalFlush > Dictation > Live (mic/system round-robin) > Backfill`. Dictation chunks jump the queue past session live chunks but cannot preempt an in-flight sidecar job — once a job has crossed into the sidecar, `Dictation` waits for it to finish.
- **Per-producer busy bitmask** `{LiveMic, LiveSystem, Dictation}` gates `Backfill`. Admitted only when every bit is clear; one runtime clearing its bit while another is still busy can't unblock backfill.
- **Sole caller of `TranscriptionClient::transcribe_with`**, which keeps sidecar respawn race-free (the worker is the only long-lived `Arc<TranscriptionClient>` holder, so `Arc::try_unwrap` succeeds at respawn time).
- **`submit()` rejects after shutdown.** Returns `Result<oneshot::Receiver<JobOutcome>, SchedulerError>` and rejects with `Shutdown` once the scheduler is non-`Running`. Protects `Arc<Scheduler>` clones held by racing callers (e.g. a session-stop racing engine shutdown) from enqueueing into a dead worker. Taking the scheduler out of app-state alone is insufficient — `Arc` clones outlive the slot.
- **Lifecycle states** `Running | ShuttingDown | Terminal`. `shutdown_client(timeout)` transitions through ShuttingDown to Terminal: drains the worker, takes the inner client, calls `client.shutdown().await`. Idempotent; safe to call multiple times. The 5-minute default timeout caps a wedged-sidecar worst case.

### Dictation Commands (`commands/dictation.rs`)
| Command | Args | Returns |
|---------|------|---------|
| `clipboard_paste` | `text: String, auto_paste: bool` | `()` |

Writes `text` to system clipboard via `pbcopy` (macOS) or `clip` (Windows). If `auto_paste` is true, waits 50ms then simulates Cmd+V via `osascript` (macOS only).

### Export Commands (`commands/export.rs`)
| Command | Args | Returns |
|---------|------|---------|
| `write_text_file` | `path: String, contents: String` | `()` |

Writes `contents` to `path` (the user's save-dialog choice) for transcript export. A trusted-renderer boundary: it refuses any path whose extension is not a text-export type (`md`/`markdown`/`txt`/`text`), and the `fs` plugin grant stays read-only so this is the only renderer-side write path.

### Recording Journal (`recording_journal.rs`, `commands/logs.rs`)
| Command | Args | Returns |
|---------|------|---------|
| `read_recording_journal` | — | `Vec<RecordingJournalEntry { ts_ms, session_id, elapsed_ms, event }>` |

The live loop writes one `tracing` event per recording milestone on the `recording_journal` target: started, Rewind saved, device switched or kept, stream restarted, restart failed, fell behind, chunk failed, stopped (with a reason), audio saved, no audio, and interrupted (written by the launch sweep for recordings the app didn't finish). Each line body is JSON with the session id, the time since the recording started, and a typed `RecordingJournalEvent` that has no field for transcript text. Dictation runs are not journalled. The events live in the rotating daily `yapstack.log.*` files, so they share that retention; `read_recording_journal` scans those files and Settings › Advanced › Diagnostics shows one session at a time, with Copy.

### System Volume Commands (`commands/system_volume.rs`)
| Command | Args | Returns |
|---------|------|---------|
| `apply_volume_duck` | `target: f32` (0.0..=1.0) | `()` |
| `restore_volume` | — | `()` |

Generic ducking surface — the commands know nothing about dictation; callers decide policy. `apply_volume_duck` lowers the default output to `target`, snapshotting `(device_id, prior_level)` on the first apply of a duck cycle. No-op when the current level is already at or below `target` (no snapshot is taken — restore stays a no-op). `restore_volume` puts the snapshotted device back to its prior level even if the system default has since changed; it's also a no-op if no snapshot is held. Both commands swallow platform errors and return `()` because volume control is a UX nicety, not load-bearing for the caller. macOS only today; Windows / Linux are no-op stubs.

### Overlay Panel Commands (`commands/mod.rs`)
| Command | Args | Returns |
|---------|------|---------|
| `show_overlay_panel` | `label: String` | `()` |
| `hide_overlay_panel` | `label: String` | `()` |

Platform-specific: macOS uses `tauri-nspanel` `ManagerExt::get_webview_panel()` on the main thread, non-macOS falls back to `WebviewWindow` show/hide. Returns `Ok(())` even if window not found (no-op). Each show or hide emits `overlay-panel:visibility` (`{ label, visible }`) to every window, so a surface that shares an overlay's spot can make way for it. Showing first carries the overlay onto the active display (`commands/pointer_display.rs`), the one the user works on: whichever display the pointer or, on macOS, the frontmost app's front window moved to last. The window is read from `CGWindowListCopyWindowInfo` (frames and owners only, so no permission) as an overlay shows or a dictation starts, and on every app switch (`NSWorkspaceDidActivateApplicationNotification`, which always counts as a move) and Space switch (counts only if the window changed display), so Cmd-Tab or a Space switch moves the user as a mouse move does. The switch names the app it activated; if that app has no window listed yet (a switch to another Space or a full-screen app), it is looked at once more 150 ms later, and an app with no window at all leaves the pointer to decide. Transparent windows and windows under 50 pt on a side don't count, and a display that is unplugged takes its focus record with it. Off macOS the pointer alone decides. The carry: on each axis it keeps its gap to the nearer edge of the display frame, or stays centred, scaled to the new display's density, and a window that sat clear of the old display's menu bar, dock or taskbar is clamped inside the new one's visible frame. While the Insight card is shown, a 4 Hz watch carries it again once the active display has held 300 ms on another display, unless the pointer is on the window (hovering or dragging it). The watch reads only the pointer; focus comes from the switch notifications. Each settled move logs `followers settle on a display` and each change of active display logs `the user moved to another display` at debug level. The dictation overlay moves only when it shows. Geometry is AppKit points on macOS and physical pixels elsewhere.

### Active ambient display (`commands/ambient.rs`)
| Command | Args | Returns |
|---------|------|---------|
| `active_ambient_display` | — | `AmbientDisplay` |

The active display (see Overlay Panel Commands) as the ambient surface would draw on it (`notch`, or a `pill` with its anchor), read without moving or showing the window. `useDictation` asks it as a dictation starts (macOS only) to put the dictation in the notch or in the pill.

### Presence Commands (`commands/presence.rs`)
| Command | Args | Returns |
|---------|------|---------|
| `get_shell_presence` | — | `ShellPresence` |
| `claim_shell_presence` | `generation: u64, claims: PresenceClaim[]` | `()` |

`ShellPresence` is `{ seq, state, title, detail, kept, action }`, where `state` is `idle`, `rewind_on`, `capture` or `needs_you` (precedence `needs_you` > `capture` > `rewind_on` > `idle`) and `title`/`detail` are the words every surface shows. `kept` says whether any audio is being saved and is read from capture truth alone, never from a claim. `action` is set only for `needs_you`: `{ kind, label }` with `kind` `retry_speech` or `open_audio_settings`; the status card runs it. Rust derives it from capture truth: the audio manager status plus the session and dictation runtime slots. The main window holds the speech-engine phase (`speech_loading`, `speech_failed`) as a leased claim, renewed every 1.5 s and dropped 5 s after the last renewal; a claim with a generation no newer than the last one accepted is ignored, and an empty set releases the lease. Live capture always outranks a claim. Every change is emitted as the `shell-presence` event with a `seq` that increases by one; windows listen first, then call the getter, and keep the highest `seq`.

### Agent Connections (`commands/agents.rs`)
| Command | Args | Returns |
|---------|------|---------|
| `get_agent_connections` | — | `AgentConnections` |

`AgentConnections` is `{ seq, enabled, connected }`, where each entry of `connected` is `{ client, sessions, lastReadAt }`, one per AI app. The event `agent-connections` carries it on every change; keep the highest `seq`. The event `agent-requests` carries `AgentRequest[]`, the requests logged since the last one, oldest first.

### Duplicate Line Commands (`commands/duplicate_lines.rs`)
| Command | Args | Returns |
|---------|------|---------|
| `find_duplicate_lines` | `sessionId: String` | `DuplicateLines` |
| `hide_duplicate_lines` | `sessionId: String, ids: Vec<String>` | `u32`, how many were hidden |
| `show_duplicate_lines` | `sessionId: String, runs: Vec<String>` | `()` |

`DuplicateLines` is `{ copies, offered, partlyCopied }`: the ids of microphone lines that repeat the system audio, whether there are enough to offer hiding them, and how many more are only partly copied (never hidden). The runs to bring back are the rows' own `auto_hidden_by`. A session that isn't `completed` has none. `hide_duplicate_lines` leaves out any id that is no longer a copy or that the user has edited, hidden or shown.

### Personal Stats Commands (`commands/stats.rs`)

| Command | Parameters | Returns | Description |
|---------|-----------|---------|-------------|
| `get_personal_stats` | (none) | `Result<PersonalStats, String>` | Read-only. Dictations, their words and length, words by kind of device, pace and recordings for this week and the last four, by local day. See [ARCHITECTURE.md](ARCHITECTURE.md#personal-stats). |
| `get_session_stats` | `sessionId: String` | `Result<SessionStats, String>` | Read-only. The person's own part in a finished recording (`kind: "share"`: their share, and their usual range in their other calls, null below 10), or `kind: "without"` and the `reason`. |
| `get_call_stats` | (none) | `Result<CallStats, String>` | Read-only. Their share of each recording of the last four weeks that has one (null until its copied lines are hidden), and their usual range, null below 10 calls. |

### Tray Panel Commands (`commands/tray_panel.rs`)
| Command | Args | Returns |
|---------|------|---------|
| `hide_tray_panel` | — | `()` |
| `fit_tray_panel` | `height: f64` (logical points) | `()` |
| `paste_from_panel` | `text: String` | `Result<PanelPaste, CommandError>` (`pasted` \| `needs_accessibility`) |

The `tray-panel` window (320 wide, own entry `tray-panel.html`, own capability with `core:default` plus `opener:allow-open-url` scoped to the Accessibility pane of System Settings) is created hidden at startup. Left click on the tray icon toggles it; right click keeps the native menu. The page paints the main window's `--background` with the app's own tokens and components, so the panel reads as the same app in both themes. The window is transparent around the page's rounded corners (12 pt on macOS, 8 px on Windows). The page reports its content height through `fit_tray_panel`, capped at 560, so the window hugs the content. Rust hangs the panel off the edge the icon's bar runs along (the side of the work area the icon lies beyond, or the nearest monitor edge when the bar hides), keeps it clear of the bar's thickness (at least to the icon's far side, and on Windows the taskbar rect from `SHAppBarMessage(ABM_GETTASKBARPOS)`, which an auto-hidden bar keeps), 6 pt off the macOS menu bar or 12 px off a Windows taskbar, and emits `tray-panel:opened` / `tray-panel:closed`. On macOS it is a key-capable, non-activating `NSPanel` at `PopUpMenu` level that joins all Spaces and full-screen apps; it closes when it resigns key. On Windows it closes on blur. Neither closes while the pointer is on the tray icon, so the icon click itself is the toggle. The panel never opens the database: on `tray-panel:opened` the main window (`useTrayPanelFeed`) replies with a `tray-panel:snapshot` projected from loaded store data and pushes a new one whenever an input changes while the panel is open. Panel requests go to main as `tray:new-session`, `tray:new-session-all`, `tray:stop-session`, `shell:open-main`, `shell:run` and `tray-panel:set-hide-text`.

`paste_from_panel` (macOS; the Paste control is absent on Windows) checks `AXIsProcessTrusted`. Without Accessibility it copies the text and returns `needs_accessibility`, and the panel shows a sentence with a button to System Settings. Otherwise it hides the panel, which hands key focus back to the user's app because the panel never activated YapStack, then runs the dictation paste path (`clipboard_paste(text, true)`).

### Ambient Commands (`commands/ambient.rs`)
| Command | Args | Returns |
|---------|------|---------|
| `fit_ambient` | `width: f64, height: f64` (logical points), `levels: bool`, `hit: WindowRect \| null` (`{ x, y, width, height }`, window top-left space) | `Result<AmbientDisplay, CommandError>` |

The `ambient` window (own entry `ambient.html`, own capability with `core:default` only, `focusable: false`, `contentProtected: true`, which asks the system to leave it out of screen capture) is the surface that speaks only while something is live or just happened. It is created hidden. The page decides what to draw and asks for a window size with `fit_ambient`; Rust reads every display on each call, picks one (`choose`) and hangs the envelope from it. An empty fit goes home: the notched screen if there is one, so an idle Mac rests on its notch, otherwise the active display. The bare notch stays on its screen; a fit counts as the bare notch when its `hit` rect is the notch's size (within half a point), since the window itself is larger. A surface that shows more stays on its display; anything else appears on the active display. When that display differs from the one the page last learned, the window stays hidden and the call returns the new display, so the page remounts and fits again. While the surface shows more than the bare notch, the follow watch (see Overlay Panel Commands) emits `ambient:display-changed` once the active display settles on another one; the page (holding it while its card is open) answers with an empty fit and a fresh surface, which reappears there:

- **Notched screen** (`{ kind: "notch", width, height }`): the notch rect is the gap between `NSScreen.auxiliaryTopLeftArea` and `auxiliaryTopRightArea`, `safeAreaInsets.top` tall, widened 2 pt into the bezel on each side. The window is centred on it and pinned to the screen top. The page sizes the window once per display, for the open card (460 pt plus shadow and overshoot, with room for the card's body below the notch), and draws every face inside it. While live insights are docked it grows once more, before the drawer opens, to room for the tallest drawer (`DRAWER_BODY_MAX` below the notch); a top-centre frame keeps what it draws in place. It grows only then or if a face outgrows it, and never shrinks while the display lasts, because each resize shows WebKit's stale layer offset for a frame. At rest the shape is exactly the notch rect, where the menu bar never draws.
- **Other Macs and displays** (`{ kind: "pill", anchor: "top" }`): centred under that display's menu bar (`frame.maxY - visibleFrame.maxY`, or the status bar thickness while the bar hides). Only the first screen has a menu bar unless "Displays have separate Spaces" is on (`NSScreen.screensHaveSeparateSpaces`); on a screen without one the pill hangs from the top edge.
- **Windows** (`{ kind: "pill", anchor: "bottom" }`, or `"top"` for a top taskbar): bottom-centre of the chosen monitor's work area, clear of an auto-hidden bar's band (the taskbar rect from `SHAppBarMessage(ABM_GETTASKBARPOS)`, as for the tray panel). The shell reports only the primary taskbar, so on another monitor the pill rests on the bottom of the work area, which already excludes a taskbar there. Side taskbars leave it at the bottom.

An empty envelope hides the window. `levels` registers the window as a level-drawing surface (`LevelSurface::Ambient`) only while it is shown and its face draws the live level, so `audio-level` streams only then. On macOS the window is a non-activating `NSPanel` that never becomes key, at `MainMenu + 3`, joining all Spaces and full-screen Spaces as a stationary window that ignores the window cycle (`can_join_all_spaces`, `full_screen_auxiliary`, `stationary`, `ignores_cycle`). The panel ignores mouse events by default, so the transparent window never swallows a click on the menu bar beside the notch. Windows gets the same behaviour from the window's `set_ignore_cursor_events`. `hit` is the rect the shape occupies (during a spring, the bounding box of where it is and where it is going; once settled, its resting rect). Global and local `NSEvent` mouse-moved monitors, plus a reconcile after every fit, hit-test `NSEvent.mouseLocation` against it (`hit_test`): the panel takes mouse events only while the pointer is inside the rect, and `ambient:hover` (`true`/`false`) fires only on change, entering inside the rect and leaving only 4 pt past it. A shape that shrinks under a still pointer ends the hover. Off macOS there is no system pointer monitor, so a 33 ms poll of the cursor against the window's position (physical pixels, converted to the window's logical points by `window_point`) runs the same `hit_test`, toggles `set_ignore_cursor_events` on change and emits the same `ambient:hover`. The poll starts with a fit that shows a shape and ends on the first reading after a fit hides it.

The page never opens the database. It reads presence from Rust, asks main for an `ambient:snapshot` (`{ session: { title, startedAt } | null, insight: InsightStateEvent | null }`) with `ambient:request-snapshot` when it loads, and main (`useAmbientFeed`) pushes a new one when the recording changes. Main also emits `ambient:flash` (`{ kind: "saved", title, seconds }` when a stop finishes saving, `{ kind: "update" }` when an update becomes ready, a dictation's `{ kind: "delivered", delivery, reason }`, and, for a dictation in the notch, `{ kind: "dictation-issue", issue, retry }`), and `ambient:dictation` (`{ state, slotName? }`) while a dictation shows in the notch. A Pasted flash and every other face give way while the dictation overlay is shown at the same spot above the taskbar. Card actions reuse the panel's events: `tray:stop-session`, `shell:run` (the needs-you fix and `install_update`) and `shell:open-main`. Open provider on a delivered flash whose AI rewrite failed sends `dictation:open-ai-settings`.

`insight` is the Current Insight while live insights are on and docked (null when they are off or torn off). Main renders its Markdown to sanitized `html`, so the page needs neither the store nor the AI stack. While recording it draws a drawer face: the wings with the insight below (above on a taskbar pill), whose rect is the `hit` rect. Its header picks another insight or turns it off for this recording (`insight:change-active`, `insight:hide-request`), opens Settings on an error (`shell:open-main` with `"settings"`), folds the drawer, and breaks it away (`insight:place` with `"torn"`). The torn-off card is the `insight` overlay window (`index.html?window=insight`, 360 wide, its height following its content): it asks for `insight:state` with `insight:request-state` when it loads, and docks back with `insight:place` `"docked"` from its button or when a drag ends centred within 48 pt of the edge the surface hangs from. Main (`useInsightController`) keeps the placement as runtime store state and shows the card window while insights are live and torn off.

### Quit guard (`quit_guard.rs`)

Every quit (⌘Q, the tray menu's Quit, the panel's Quit through `process:allow-exit`) arrives as `RunEvent::ExitRequested`. While a session is recording or saving (read from the same capture truth the presence loop reads), Rust calls `prevent_exit`, shows the main window and emits `app:confirm-quit`. The main window's `QuitConfirmDialog` asks the user. On confirm it stops the session and emits `app:quit-confirmed`. Rust then quits as soon as the session has finished saving. Otherwise quit is immediate, and the shutdown signal goes out only once an exit is allowed. `AppHandle::restart` (the updater) is not preventable.

### Autostart Commands (`commands/mod.rs`)
| Command | Args | Returns |
|---------|------|---------|
| `get_autostart_enabled` | — | `bool` |
| `set_autostart_enabled` | `enabled: bool` | `()` |

Uses `tauri-plugin-autostart` `AutoLaunchManager` from app state. Errors mapped to `CommandError::Internal`.

### DTO Pattern
Domain types (yapstack-common, yapstack-audio, yapstack-transcription) do not derive `specta::Type`. Tauri commands use DTO structs that derive `specta::Type` + `Serialize` and implement `From<DomainType>`. This keeps the specta/tauri dependency out of library crates.

**`MixConfigDto`** validates gain values via `sanitized()` — non-finite or negative gains are clamped to `1.0`.

### Custom URI Scheme: `audio-stream`

Registered in `lib.rs` via `register_uri_scheme_protocol`. Serves session audio
files (`.wav` or `.mp3`) from any directory in the `TrustedAudioDirs` allow-list
— seeded at startup from the app's audio folder and `audio_save_locations`,
and grown each time Rust finalizes a part. Two URL forms:

```
audio-stream://localhost/{absolute-file-path}     # primary; emitted by convertFileSrc(absPath, "audio-stream")
audio-stream://localhost/{filename}               # legacy; resolves under $APP_DATA_DIR/audio/
```

| Method | Status | Description |
|--------|--------|-------------|
| GET (no Range header) | 200 | Full file, `Content-Type: audio/wav` or `audio/mpeg`, `Accept-Ranges: bytes` |
| GET (Range: bytes=N-M) | 206 | Partial content, `Content-Range: bytes N-M/total` |
| Bad extension / traversal | 400 | Path doesn't end in `.wav`/`.mp3`, or relative path contains `/`, `\`, `..` |
| Untrusted absolute path | 403 | Absolute path is outside every `TrustedAudioDirs` entry |
| File not found | 404 | File doesn't exist |

Frontend helper: `convertFileSrc(absPath, "audio-stream")` generates the URL.
Pass the full persisted part path (from `session_audio_parts.file_path`) — the
synthesized `{session_id}.{part_index}.{ext}` form would skip parts whose
`audio_save_location` differs from the current setting.

---

## Sync (yapstack-desktop, yapstack-common)

The sync surface is specified in [`SYNC_SPEC.md`](SYNC_SPEC.md) (§3 component map, §5
lifecycle, §9.1 relay routes) and its cryptography in [`CRYPTO_SPEC.md`](CRYPTO_SPEC.md).
This section is the exact shape of what the front end and the relay exchange. Every
command below lives in `apps/desktop/src-tauri/src/sync.rs`, is registered only when the
`sync` cargo feature is on, and is invoked through the hand-typed wrappers in
`apps/desktop/src/lib/sync.ts`. `Result<_, String>` errors are surfaced verbatim to the
user (posture: nothing auto-routes or falls back).

### Sync Commands (`sync.rs`)
| Command | Args | Returns | Notes |
|---------|------|---------|-------|
| `sync_probe` | `serverUrl: string` | `RelayProbeOk` / `RelayProbeError` | typed reachability probe of `GET /sync/info`; a version gap is advisory on success |
| `sync_status` | — | `SyncStatusDto` | polled by the sidebar glyph and the Sync page; never touches the keychain (in-process cache) |
| `sync_signup` | `{ serverUrl, email, password }` | `SignupResultDto` | creates the account and the epoch-0 roster; returns the recovery code **once** |
| `sync_login_begin` | `serverUrl, email` | `LoginBeginResultDto` | fetches `salt_enc` and the sign-in challenge; `saltMismatch: true` stops the wizard |
| `sync_login_finish` | `password` | `SyncStatusDto` | derives `auth_key`, signs the challenge with the device key (A10), verifies the served roster; the device is `pending` until approved |
| `sync_recover` | `serverUrl, email, recoveryCode` | `SyncStatusDto` | recovery-code sign-in with proof of possession; re-admits this device to the roster once if it is not a member (A7) |
| `sync_change_password` | `currentPassword: string \| null, newPassword` | `void` | `currentPassword` may be null within 15 min of a recovery sign-in on this device (A9 waiver); other devices are signed out by the relay |
| `sync_recovery_code_status` | — | `RecoveryCodeStatusDto` / `RecoveryCodeStop` | asks the relay; whether a fingerprint or face can be used, when the code last changed, the last code shown here while it is unsettled, and a notice until it is dismissed. If the relay can't answer, `problem` says why; it is an error only when signed out |
| `sync_make_recovery_code` | `password: string \| null` | `NewRecoveryCodeDto` / `RecoveryCodeStop` | the owner check (null asks for a fingerprint or face), then a new code, **not active yet**; the code is returned once and stored nowhere |
| `sync_activate_recovery_code` | — | `RecoveryCodeOutcome` | after the person saved the code: replaces the old one. Safe to call again, also after it succeeded |
| `sync_cancel_recovery_code` | — | `void` | drops the code that was made. The record of one that was sent stays until it is settled |
| `sync_dismiss_recovery_code_notice` | `version: number` | `void` | the person read the notice that carried `version` |
| `sync_enable` | — | `SyncStatusDto` | refuses a pending, removed or unlisted device; idempotent cutover, account binding, drain start |
| `sync_disable` | — | `SyncStatusDto` | stops every lane and persists `syncEnabled = false`; the session and the CRR database are kept |
| `sync_approve_device` | `fingerprint` | `SyncStatusDto` | re-anchors on the authoritative roster, admits the pending device, signs `counter + 1` |
| `sync_remove_device` | `fingerprint, password` | `SyncStatusDto` | never this device; re-signs the roster without the target and re-authenticates with the current password |
| `sync_sign_out` | — | `void` | deletes the session; keeps the device identity and the account anchor |
| `sync_forget_account` | `serverUrl, email` | `void` | clears the account anchor (next sign-in is trust-on-first-use); no UI invokes it |
| `sync_retry_crypto_quarantine` | — | `number` | re-attempts every stored unreadable change; returns how many merged |
| `audio_enqueue_session` | `sessionId` | `number` | queues the session's parts for encrypted upload (NORMAL priority) |
| `audio_enqueue_dictation` | `dictationId` | `number` | same for a dictation recording |
| `audio_retry_failed_uploads` | — | `number` | re-arms `failed` upload rows |
| `audio_prepare_part` | `partId, highPriority?: boolean` | `AudioPreparePartDto` | polled by the player; resolves local file → fetch cache → download |
| `audio_cancel_part` | `partId` | `void` | cancels an in-flight download |
| `audio_release_part` | `partId` | `boolean` | drops a still-queued part on navigate-away (an in-flight download completes into the cache) |
| `audio_cache_stats` | — | `AudioCacheStatsDto` | size of the fetched-audio cache |
| `audio_cache_clear` | — | `AudioCacheStatsDto` | clears it, skipping in-flight parts |

### Sync DTOs (`sync.rs`, camelCase over IPC)
```rust
// sync_recovery_code.rs. Enums are tagged objects: { reason }, { kind }, { outcome }.
pub struct RecoveryCodeStatusDto {
    biometrics: bool,                  // false: ask for the account password
    problem: Option<RecoveryCodeStop>, // why the relay couldn't say; then changed_at and notice are None
    changed_at: Option<String>,        // RFC 3339; None for the code from sign-up
    waiting: bool,                     // a code was shown in this run and can still be made active
    last_code: Option<LastRecoveryCode>, // the last code shown here, while nothing settles it
    notice: Option<RecoveryCodeNotice>,
}
pub enum LastRecoveryCode {            // plain strings
    NeverSent,                         // it isn't active
    Unconfirmed,                       // it or one before it was sent, unsettled: keep them all
}
pub enum RecoveryCodeNotice {          // shown until dismissed
    ChangedElsewhere { device: Option<String>, version: u32 },
    WentBack { version: u32 },         // the relay has an earlier code again, e.g. after a restore
    LastCodeActive { version: u32 },   // the last code shown here counts, though no answer arrived
    EarlierCodeActive { version: u32 }, // one shown before the last one counts, though no answer arrived
    LastCodeNotActive { version: u32 },
}
pub enum RecoveryCodeOutcome {
    Active,
    Replaced { device: Option<String>, this_device: bool }, // another code was first
    NotActive { why: RecoveryCodeStop, can_retry: bool },   // nothing was changed
    Unknown { why: RecoveryCodeStop },                      // nothing proves it: keep both codes
}
pub enum RecoveryCodeStop {
    SignedOut, NotApproved, RelayNeedsUpdate, Unreachable, TooManyTries,
    KeyMismatch,                       // this device doesn't hold the account's current key
    PasswordNeeded, CheckNotPassed, WrongPassword, NoCode,
    Failed { message: String },
}

pub struct SyncStatusDto {
    phase: String,                     // disconnected | connecting | connected | syncing | catching_up | auth_expired | unreachable | error
    server_url: String,
    email: Option<String>,
    device_fingerprint: Option<String>,
    roster: Vec<DeviceRosterEntryDto>, // { fingerprint, isSelf, pending, label?, platform?, lastSeen? } from GET /devices; lastSeen is stamped at most hourly, on pulls (SYNC_SPEC §6.7)
    vault_key_epoch: Option<u32>,
    roster_fingerprint: Option<String>,
    sync_enabled: bool,
    last_error: Option<String>,
    pending_entries: u64, pending_bytes: u64, acked_this_session: u64, last_success: Option<String>,
    pull_behind: u64,                  // changesets still behind the last-known relay tip
    crypto_quarantined: u64,           // durable count of unreadable changes
    audio_upload_outstanding: u64, audio_backfill_outstanding: u64, audio_upload_failed: u64,
    audio_uploaded_total: u64, audio_backfill_complete: bool,
    removed: bool,                     // this device was removed from the account by another device (SYNC_SPEC §5.7)
    capability_notice: Option<SyncCapabilityNoticeDto>, // ADR 0006 §5 lane-status notice
    version_advisory: Option<VersionAdvisory>,          // refreshed on the first drain cycle, on reconnect, else every 15 min (ADR 0006 §5.9)
    sync_table_setup_failures: Vec<String>,             // tables whose CreateSyncTable didn't finish at launch (SYNC_SPEC §4.3); usually empty
    relay_capability: Option<RelayCapabilityDto>,       // { required, requested } as the relay last returned them; UX only (lib/sync.ts syncCapabilityFloorReached)
}
pub struct RelayCapabilityDto { required: i32, requested: i32 }
pub enum SyncCapabilityNoticeDto {     // tagged on `kind`, kebab-case
    UpdateRequired, AnotherDeviceNeedsUpdate,
    WaitingForDevices { blockers: Vec<CapabilityBlockerDto { label?, platform?, last_seen, fingerprint? }> },
    RelayNeedsUpdate,                  // the relay answered 404/405 to PUT /sync/capability: it predates the gate
}
pub struct SignupResultDto { recovery_code: String, device_fingerprint: String }
pub struct LoginBeginResultDto { salt_mismatch: bool }
pub struct RelayProbeOk { engine_version: String, protocol_version: u32, latency_ms: u64, normalized_url: String, version_advisory: Option<VersionAdvisory> }
pub enum RelayProbeError { Unreachable { raw }, TlsError { raw }, NotARelay { raw } }   // tagged `kind`, kebab-case
pub enum AudioPreparePartDto { Ready { path }, Fetching { received, total }, Queued, NotOnServer, NoSpace { needed }, Unreachable, AuthExpired, VerificationFailed, Error { message } }   // tagged `state`, snake_case
pub struct AudioCacheStatsDto { bytes: u64, files: u64 }
```

### Relay wire types (`crates/yapstack-common/src/auth.rs`, `sync.rs`)

Shared by the desktop client and `yapstack-server`; the relay's route table is
SYNC_SPEC §9.1. `protocol_version` is **2** since CRYPTO_SPEC A10.

```rust
// POST /auth/login/begin
pub struct LoginBeginRequest  { email }
pub struct LoginBeginResponse { salt_enc, nonce: Option<String> }          // nonce: 32 random bytes, 5 min, single-use (A10); a relay that omits it is refused by the client
// POST /auth/login/finish
pub struct LoginFinishRequest { email, auth_key, client_id: Option<Uuid>, ed25519_pub: Option<String>, label: Option<String>, platform: Option<String>, nonce: Option<String>, proof: Option<String> }
pub struct LoginFinishResponse{ access_token, refresh_token, tenant_id, salt_enc, wrapped_vault_key_password, device_list: Option<Value>, signature: Option<String> }
// POST /auth/recover — same device fields and proof as login/finish (A7 + A10)
pub struct RecoverRequest     { email, recovery_auth_key, client_id: Option<Uuid>, ed25519_pub: Option<String>, label: Option<String>, platform: Option<String>, nonce: Option<String>, proof: Option<String> }
pub struct RecoverResponse    { access_token, refresh_token, tenant_id, salt_enc, wrapped_vault_key_recovery, device_list: Option<Value>, signature: Option<String> }
// PUT /auth/password (A9: salt_enc retained)
pub struct ChangePasswordRequest { current_auth_key: Option<String>, auth_key, wrapped_vault_key_password }   // current_auth_key may be omitted within 15 min of a recovery sign-in on the calling device
// PUT /devices/roster
pub struct RosterUploadRequest { device_list: Value, signature, counter, vault_key_epoch, active_devices: Vec<Uuid>, revoked_devices: Vec<Uuid>, current_auth_key: Option<String> }   // revoked_devices non-empty ⇒ current_auth_key required (§15.D)
pub struct RosterUploadResponse { counter, vault_key_epoch }
pub struct RosterFetchResponse  { device_list, signature, counter, vault_key_epoch }  // GET /devices/roster
pub struct DeviceInfo { client_id, ed25519_pub, label, platform, status: "pending" | "active" | "revoked", added_at, sync_capability, capability_seen_at: Option<String> }   // GET /devices
// POST /sync/push, GET /sync/pull, GET /sync/completeness, POST /audio/presign
pub struct PushChange { client_id, client_seq, ciphertext, schema_version, engine_version }
pub struct PushRequest { changes: Vec<PushChange> }               // ≤ 1000 changes, ≤ 5 MiB raw
pub struct PushResponse { acks: Vec<PushAck { client_id, client_seq, changeset_seq, deduplicated }>, max_changeset_seq }
pub struct PullResponse { changes: Vec<PulledChange>, next_seq, has_more, required_sync_capability, requested_sync_capability }
// Sync capability gate (ADR 0006 §5): request headers X-YapStack-Sync-Capability (pull, snapshot, raise), X-YapStack-Batch-Capability (push) and X-YapStack-Snapshot-Capability (snapshot presign content level; the client sends none yet); absent = 0
pub struct RaiseSyncCapabilityRequest { required_sync_capability }          // PUT /sync/capability → SyncCapabilityLevels; 404/405 ⇒ SyncError::CapabilityGateMissing (client)
pub struct SyncCapabilityLevels { required_sync_capability, requested_sync_capability }
pub struct SyncCapabilityRefusal { code: "update_required" (426) | "sync_capability_floor" (409), message, required_sync_capability, requested_sync_capability }
pub struct SyncCapabilityBlocked { code: "sync_capability_blocked", message, required_sync_capability, requested_sync_capability, blockers: Vec<CapabilityBlocker { client_id, label, platform, sync_capability, capability_seen_at }> }   // 409 from PUT /sync/capability
pub struct CompletenessResponse { max_changeset_seq, count, contiguous, per_client: Vec<ClientTail { client_id, max_client_seq }> }
pub struct PresignResponse { already_exists, upload_url: Option<String>, object_key, content_length }
```

The exact field list of each struct (serde renames, optional fields) is the Rust source;
this table is the contract summary.

## SQLite Schema (Frontend)

Managed by the repo-owned command backend (`src-tauri/src/db_service.rs`, `src/lib/db-backend.ts`) with migrations in `crates/yapstack-schema` (ADR 0014). Frontend types in `src/lib/db.ts`. When the `sync` feature is on and sync has been turned on, twelve of these tables are cr-sqlite CRRs (SYNC_SPEC §4.1).

### Tables

**sessions**
| Column | Type | Notes |
|--------|------|-------|
| `id` | TEXT PK | UUID |
| `title` | TEXT | Default '' |
| `created_at` | TEXT | `datetime('now')` |
| `updated_at` | TEXT | `datetime('now')` |
| `source` | TEXT | 'Mixed', 'MicOnly', 'SystemOnly' |
| `status` | TEXT | 'recording', 'completed' |
| `duration_seconds` | REAL | Nullable |
| `total_segments` | INTEGER | Default 0 |
| `folder_id` | TEXT FK | Nullable, references folders(id) |
| `is_pinned` | INTEGER | 0 or 1 |
| `pinned_at` | TEXT | Nullable |
| `session_type` | TEXT | 'transcription' or 'manual' |
| `wav_file_path` | TEXT | Nullable. Legacy column retained as a fallback duration source; `session_audio_parts.file_path` is the durable source of truth (and may point to `.wav` or `.mp3`). |
| `wav_duration_seconds` | REAL | Nullable. Legacy fallback when no `session_audio_parts` rows exist. |
| `sort_order` | INTEGER | Default 0 |
| `recording_device_id` | TEXT | Nullable (v16). Fingerprint of the device that recorded the session; synced. Drives the read-only "Live on <device>" view and the ownership-gated boot sweep (SYNC_SPEC §4.4, §8). |

**segments**
| Column | Type | Notes |
|--------|------|-------|
| `id` | TEXT PK | UUID |
| `session_id` | TEXT FK | References sessions(id) CASCADE |
| `source` | TEXT | 'Mic', 'System' |
| `text` | TEXT | Current text (may be edited) |
| `audio_offset_seconds` | REAL | Timestamp in session audio |
| `chunk_duration_seconds` | REAL | |
| `confidence` | REAL | Default 1.0 |
| `created_at` | TEXT | |
| `chunk_index` | INTEGER | |
| `original_text` | TEXT | Nullable, set on first edit |
| `edited_at` | TEXT | Nullable |
| `deleted_at` | TEXT | Nullable (soft delete) |
| `hidden` | INTEGER | 1 when the user hid the line. For "is it visible" use `VISIBLE_SEGMENT` / `isSegmentHidden` ([ADR 0016](adr/0016-the-users-hides-and-the-apps-are-separate-columns.md)) |
| `auto_hidden_by` | TEXT | Nullable. `<reason>:<run id>` while the app hides the line, e.g. `duplicate:…`. Written only by the app. Migration v35 |
| `keep_visible` | INTEGER | Nullable. 1 once the user has shown the line, so the app never hides it. Migration v36 |
| `speaker_id` | INTEGER | Nullable. Set by Parakeet+Sortformer diarization. Migration v31; on a CRR database it goes through the crsql alter dance, and cutover adds it through the sync engine's out-of-band ALTER path if it is missing (SYNC_SPEC §4.3). |

**folders**
| Column | Type | Notes |
|--------|------|-------|
| `id` | TEXT PK | UUID |
| `name` | TEXT | |
| `parent_id` | TEXT FK | Nullable, self-referencing |
| `sort_order` | INTEGER | Default 0 |
| `icon` | TEXT | Nullable, emoji or icon identifier |
| `color` | TEXT | Nullable, hex color |
| `description` | TEXT | Nullable, folder description for AI context |
| `created_at` | TEXT | |
| `updated_at` | TEXT | |

**notes**
| Column | Type | Notes |
|--------|------|-------|
| `id` | TEXT PK | UUID |
| `session_id` | TEXT FK UNIQUE | References sessions(id) CASCADE |
| `content` | TEXT | HTML from Tiptap editor |
| `updated_at` | TEXT | |

**note_versions**
| Column | Type | Notes |
|--------|------|-------|
| `id` | TEXT PK | UUID |
| `note_id` | TEXT FK | References notes(id) CASCADE |
| `content` | TEXT | Snapshot HTML |
| `created_at` | TEXT | |

**shares**
| Column | Type | Notes |
|--------|------|-------|
| `id` | TEXT PK | UUID |
| `folder_id` | TEXT FK | References folders(id) CASCADE |
| `shared_with_email` | TEXT | Nullable |
| `permission` | TEXT | 'viewer' default |
| `created_at` | TEXT | |
| `expires_at` | TEXT | Nullable |

**chat_messages**
| Column | Type | Notes |
|--------|------|-------|
| `id` | TEXT PK | UUID |
| `context_key` | TEXT NOT NULL | Chat context identity (session ID, folder ID, "all", or "pinned"). Index: `idx_chat_messages_context(context_key, created_at)`. |
| `session_id` | TEXT FK | Nullable. References sessions(id) CASCADE. Null for multi-session contexts. |
| `role` | TEXT | "user" or "assistant" |
| `content` | TEXT | Message text. Assistant messages may have `[tool:name] detail` prefix lines for tool badges. |
| `action` | TEXT | Nullable. AIActionType that triggered this message (e.g., "summarize", "key-points") |
| `created_at` | TEXT | ISO timestamp |

**session_folders** (many-to-many junction table)
| Column | Type | Notes |
|--------|------|-------|
| `session_id` | TEXT FK | References sessions(id) CASCADE |
| `folder_id` | TEXT FK | References folders(id) CASCADE |
| | UNIQUE | `(session_id, folder_id)` |

Indexes: `idx_session_folders_session(session_id)`, `idx_session_folders_folder(folder_id)`.

**dictation_history**
| Column | Type | Notes |
|--------|------|-------|
| `id` | TEXT PK | UUID |
| `slot_id` | TEXT | Dictation slot ID |
| `slot_name` | TEXT | Slot name at time of dictation |
| `input_text` | TEXT | Raw transcription text |
| `output_text` | TEXT | Final output (after AI processing if enabled) |
| `ai_enabled` | INTEGER | 0 or 1 |
| `ai_prompt` | TEXT | AI prompt used (if ai_enabled) |
| `output_action` | TEXT | 'paste', 'clipboard', or 'new-note' |
| `wav_file_path` | TEXT | Nullable, absolute path to the captured audio file (WAV or MP3 — column name is legacy). |
| `wav_duration_seconds` | REAL | Nullable. Seconds of audio captured, silence included. Set without `wav_file_path` on iPhone dictations, so it doesn't mean there is audio to play. |
| `session_id` | TEXT | Nullable, correlated session ID (for new-note output) |
| `created_at` | TEXT | `datetime('now')` |
| `recording_device_type` | TEXT | Nullable (v38). The kind of device it was made on: 'mac', 'windows' or 'iphone' (`yapstack_schema::DeviceType`). `NULL` or anything else is unknown. Written once ([ADR 0017](adr/0017-dictations-say-what-kind-of-device-made-them.md)) |

Indexes: `idx_dictation_history_created(created_at)`, `idx_dictation_history_slot(slot_id)`.

### Migration History
| Version | Description |
|---------|-------------|
| 1 | sessions + segments tables |
| 2 | folders table, sessions.folder_id, is_pinned, pinned_at |
| 3 | Segment editing: original_text, edited_at, deleted_at, hidden |
| 4 | notes + note_versions tables, sessions.session_type |
| 5 | sessions.wav_file_path, wav_duration_seconds (superseded by v15; columns retained as fallback duration source) |
| 6 | sessions.sort_order, shares table (table is currently dormant — defined but unused in app code) |
| 7 | chat_messages table (CASCADE on session delete) |
| 8 | chat_messages: add `context_key` NOT NULL, make `session_id` nullable, add `idx_chat_messages_context` index |
| 9 | folders: add `icon`, `color`, `description` columns. New `session_folders` junction table (many-to-many) with unique constraint and indexes |
| 10 | `dictation_history` table with indexes |
| 11 | `tags` and `session_tags` tables (flat, AI-applied metadata; folders remain the primary organizational primitive) |
| 12 | FTS5 search tables (`segments_fts`, `notes_fts`, `sessions_fts`, `dictations_fts`) with backfill + sync triggers |
| 13 | `chat_messages.tool_calls` column (persisted tool-call stream for replay) |
| 14 | `chat_messages` per-LLM-response columns (`send_id`, `sequence`, `tool_call_id`, `observation`, `status`) for accurate multi-turn replay |
| 15 | `session_audio_parts` table (id, session_id, part_index, file_path, format, duration_seconds, sample_rate, created_at). Backfilled from legacy `wav_file_path` rows. Durable source of truth for session audio files; resumable sessions append a new row per resume. |
| 16 | `sessions.recording_device_id` attribution column (synced; see SYNC_SPEC §4.4). |
| 17 | `chat_context_settings` table (`context_key` PK, `profile_id` nullable, `updated_at`): per-chat-context AI override, by Profile id until v32 moved it to `model_ref`. `CREATE TABLE IF NOT EXISTS`, because earlier builds also created it from the renderer. |
| 18 | Restores the synced-table secondary indexes lost at sync cutover (`SyncIndex`). |
| 31 | `segments.speaker_id INTEGER` (diarization). Earlier builds added it from the renderer; on those databases the runner records v31 without re-running it. v19–v30 are reserved. |
| 32 | `chat_context_settings.model_ref TEXT` (ADR 0012): the per-chat override as a JSON model reference `{kind,label,model}`; `NULL` follows the defaults. The renderer backfills it once from `profile_id` after persist v35, then nulls `profile_id`. |
| 33 | `segments_fts` rows are numbered by session (`segments_fts_blocks`) and hold visible segments only ([ADR 0015](adr/0015-number-the-transcript-index-by-session.md)). `SyncTrigger`; both tables are local-only. Existing rows move in the background after launch. |
| 34 | `notes_fts`, `sessions_fts` and `dictations_fts` change only when their searchable text or session does, and find a row through an index on the ids in their `_content` tables, so a change no longer reads the whole index. `SyncTrigger`. |
| 35 | `segments.auto_hidden_by TEXT` ([ADR 0016](adr/0016-the-users-hides-and-the-apps-are-separate-columns.md)). |
| 36 | `segments.keep_visible INTEGER` (ADR 0016). |
| 37 | `segments_fts` leaves out lines the app hid (ADR 0016). `SyncTrigger`. |
| 38 | `dictation_history.recording_device_type TEXT` ([ADR 0017](adr/0017-dictations-say-what-kind-of-device-made-them.md)). The iPhone labels the rows it already has in the same transaction. |

**Runtime schema patches** (in `db::ensure_runtime_schema()`, applied at startup before the command backend serves queries):

- Creates `audio_save_locations` table (idempotent) — every directory the app has written audio into. Startup scans these folders.
- Adds the missing `session_audio_parts` row for each recording file there that has audio and a session.
- Then sweeps stale `recording`-status sessions left by a prior crash: deletes those with no transcript and no part row, and marks the rest `completed` with a duration from `session_audio_parts` or `segments`.

The frontend runs no DDL. Every other table, column, index, FTS5 table and trigger comes from the numbered migrations ([ADR 0014](adr/0014-rust-migrations-own-local-schema.md)).

### Settings Persistence (Zustand)

Settings are stored via Zustand's `persist` middleware with `localStorage`. Schema versioned (currently **v32**).

| Version | Description |
|---------|-------------|
| 0→1 | `graceSeconds` → `backfillSeconds` |
| 1→2 | Added `silenceDurationMs`, `maxChunkSeconds`, `overlapSeconds` |
| 2→3 | Reset aggressive defaults (500ms→800ms, 15s→30s, 0.5s→1.0s) |
| 3→4 | Added `promptContextChars` |
| 4→5 | Added `theme` (light/dark/system) |
| 5→6 | Added `sidebarCollapsed` |
| 6→7 | Added `bufferMaxSeconds` (300), removed `backfillSeconds` |
| 7→8 | Added `ai` settings (provider config, API keys, model selection) |
| 8→9 | Added `shortcutBindings` (Record<string, string> override map) |
| 9→10 | Added `audioSaveLocation: string \| null` |
| 10→11 | Added `dictation: DictationSettings` with defaults |
| 11→12 | Added `outputAction` field to existing `DictationSlot`s (default `"paste"`) |
| 12→13 | Added `showRecordingIndicator: boolean` (default `true`) |
| 13→14 | Changed default model `Base` → `Small`, default capture `MicOnly` → `Mixed` (migrates existing users) |
| 14→15 | Added `promptDecaySilenceSeconds` (default 5) — seconds of all-source silence before clearing prompt context |
| 15→16 | Added `activationMode` to dictation settings (default `"hold"`) |
| 16→17 | Existing users marked `onboardingCompleted = true` so they skip the first-run flow |
| 17→18 | `onboardingCompleted` boolean → structured `onboarding: { completedFlows: Record<string, ISO> }` |
| 18→19 | Default `Control+Shift+Space` binding written to dictation slot 1 if missing |
| 19→20 | Replace name-based `selectedMicDevice` with stable id-based `selectedMicDeviceId` (reset to null on upgrade — user re-picks once) |
| 20→21 | Added `audioExportFormat` (default `"mp3"`) and `mp3Bitrate` (default 64) |
| 21→22 | Engines become first-class peers: added `selectedEngine` (default `"Whisper"`), `selectedParakeetVariant` (`"TdtV3"`), `diarizationEnabled` (`false`), `speakerNames: Record<string, Record<number, string>>` |
| 22→23 | Force-disable `diarizationEnabled` on upgrade. Sortformer's chunk-local speaker IDs cause the same person to flip across speaker numbers across chunk boundaries; the IPC + DB + sidecar plumbing stays intact so re-enable is one line away once session-stable IDs land. |
| 23→24 | Added dictation volume-ducking settings (`dictationDuckEnabled`, `dictationDuckTarget`; later reduce-by `dictationDuckAmount`). |
| 24→25 | AI refactor: populate `aiConfig` (Connections / Profiles / Assignments) from the legacy single-provider `ai` shape; set each dictation slot's `profileId`. Legacy `ai` left in place as the re-migration safety net. |
| 25→26 | Added `insights: InsightsSettings` (Live Insights) with empty defaults. |
| 26→27 | Insights: `activeInsightId` → `defaultInsightId` (session-start default; the runtime "current" insight is non-persisted). |
| 27→28 | Insight cadence: per-slot `heartbeatSeconds` (fixed interval) → `trigger` (threshold / settle / floor / ceiling), mapped to a behavior-preserving interval. |
| 28→29 | Insight cadence presets renamed (`summary`/`jargon`/`topic` → tempo tiers `responsive`/`balanced`/`relaxed`); added Insight `type`. |
| 29→30 | Dropped the redundant per-Insight `enabled` flag. |
| 30→31 | Remove the redundant `_legacyAi` snapshot written by an early build of the AI refactor (duplicate of legacy `ai`, including plaintext keys, never read). |
| 31→32 | No-op. It first held the Whisper coercion (`coerceWhisperSettings`), removed before release by the ADR 0005 amendment. |
| 32→33 | A persisted `selectedEngine` other than `"Parakeet"` (an alpha.12 Whisper user) becomes `"Parakeet"`, and the removed fp32 variant `selectedParakeetVariant: "TdtV3"` becomes `"TdtV3Int8"`. |
| 34→35 | Providers and portable model references (ADR 0012, `migrateProfilesToModelRefs`). Connections become providers (labels de-duplicated per kind), Profiles become model references, the chat assignment becomes `defaultModel` and the actions assignment a usage default (`"inherit"` when it matches chat). Slots with no Profile become `"off"`; Insights with no Profile become `"inherit"`. Writes the keyless `chatOverrideBackfill` map for the v32 column backfill. |
| 36→37 | Drop `showRecordingIndicator`: the floating recording indicator is retired and the ambient surface is the one recording indicator, always on. |

---

## AI Chat Frontend API

### `lib/ai.ts`

> **Providers and model references** (ADR 0012). A **Provider** is a configured backend with a device-local id, a kind and an account label unique per kind. A **ModelRef** `(kind, label, model)` is a portable value stored wherever a model is chosen; each device resolves it to its provider with the same kind and label. Persist v35 migrated the earlier Connections, Profiles and Assignments.

**Types**
| Type | Fields |
|------|--------|
| `AIProviderKind` | `"openai" \| "anthropic" \| "gemini" \| "openrouter" \| "ollama" \| "lmstudio" \| "llamacpp" \| "custom"`. `PROVIDER_KINDS` holds each kind's name, Connect group (cloud, local or custom), default address, whether it needs a key, its key link and key prefix. Anthropic and Gemini are reached through their OpenAI-compatible chat endpoints |
| `Provider` | `{ id, kind: AIProviderKind, label, baseUrl, apiKey, enabled, availableModels?, fetchedAt?, fetchError? }`. `enabled: false` keeps the key and catalogue; `fetchError` is the last check's failure in plain words |
| `ModelRef` | `{ kind: AIProviderKind, label, model }` |
| `ModelChoice` / `SlotModelChoice` | `ModelRef \| "inherit"` / `ModelChoice \| "off"` |
| `AIConfig` | `{ providers: Provider[], defaultModel: ModelRef \| null, usageDefaults: Record<"actions" \| "dictation" \| "insights", ModelChoice>, favorites?: ModelRef[], recents?: ModelRef[] }`. `favorites` are starred models; `recents` are the models last picked on this device, newest first |
| `ChatMessage` | `{ id, role, content, action?: AIActionType, isStreaming?, toolExecutions? }` |
| `FileAttachment` | `{ name, content }` |
| `AIActionType` | `string` — any action ID. Built-in values: `"summarize"`, `"key-points"`, `"action-items"`, `"meeting-minutes"`, `"general"`. Extensible for custom actions. |
| `ChatContext` | `{ type: "session", sessionId } \| { type: "folder", folderId } \| { type: "all" } \| { type: "pinned" } \| { type: "dictation" }` |
| `StreamEvent` | `{ type: "token", content } \| { type: "tool_calls", calls: ToolCallResult[] } \| { type: "done" }` |

**Functions**
| Function | Signature | Description |
|----------|-----------|-------------|
| `createAIClient` | `(provider: Provider) → OpenAI` | Creates an OpenAI client with kind-specific headers (blank key allowed for kinds that don't need one) |
| `testModel` | `(provider: Provider, model: string) → Promise<{ ok: true } \| { ok: false, error }>` | Sends a tiny completion; the error is the classified reason |
| `providerLocality` | `(provider: Provider) → string` | "On this computer" for a loopback address, otherwise "Sent to <label>" |
| `resolveModel` (`lib/ai-config.ts`) | `(config: AIConfig, request: ModelRequest) → ModelResolution` | The one model resolver. `request` is `{ usage: "chat" \| "actions", override }` or `{ usage: "dictation" \| "insights", choice }`. `override` is a `ModelRef` or null; `choice` is a `ModelChoice` (`SlotModelChoice` for dictation). Precedence: the chat-bar override, then the item's choice, then the usage default, then `defaultModel`; a stage passes on only when it is `"inherit"`. Returns `ready` (`source`, `provider`, `model`), `unavailable` (`reason`: `not-set-up`, or `no-provider` / `provider-off` with the `ref`, plus `message`), or `off` for a slot whose AI is off. An unresolvable choice never falls through to another model. Cases live in `lib/model-resolver-vectors.json` |
| `fetchModelList` | `(baseUrl: string, apiKey?: string) → Promise<string[]>` | Lists `<baseUrl>/models`. How Connect validates a provider and Test checks it. Throws `ModelListError` with `failure`: `key-rejected`, `unreachable`, `not-compatible`, `timed-out` or `other` (10 s timeout) |
| `describeModelListError` | `(err, kind, baseUrl) → { failure, summary, detail? }` | A model-list failure in the words Connect and the status line show; `detail` (the raw reason) only for `other` |
| `chatContextKey` | `(ctx: ChatContext) → string` | Returns context identity string for chat message persistence |
| `assembleTranscriptContext` | `(segments: DbSegment[]) → string` | Formats segments as `[seg:ID timestamp] text` lines. Filters hidden/deleted. |
| `assembleNoteContext` | `(noteHtml: string) → string` | Strips HTML to plain text |
| `assembleMultiSessionContext` | `(sessions: SessionWithNote[], includeNotes: boolean) → string` | Formats multiple sessions with optional notes for multi-session prompts |
| `buildMessages` | `(action, transcript, notes, attachments, history, userMessage?, sessionMeta?) → ChatCompletionMessageParam[]` | Builds system + history + user messages. Resolves `action` ID to directive via `ACTIONS` lookup, falling back to `GENERAL_DIRECTIVE`. Uses `getSystemPromptWithToolContext` when `sessionMeta` provided. |
| `buildMultiSessionMessages` | `(context, attachments, history, userMessage) → ChatCompletionMessageParam[]` | Builds messages for multi-session chat contexts |
| `streamChat` | `async* (client, model, messages, signal?) → AsyncGenerator<string>` | Simple text streaming (no tools) |
| `streamChatWithTools` | `async* (client, model, messages, tools, signal?) → AsyncGenerator<StreamEvent>` | Streaming with tool call accumulation |
| `markdownToBasicHtml` | `(md: string) → string` | Converts markdown to HTML via `marked` |
| `testConnection` | `(connection: Connection, model: string) → Promise<{ ok, error? }>` | Issues a minimal chat completion to confirm the Connection reaches a working server with valid credentials |
| `assembleDictationContext` | `(entries: DbDictationHistory[]) → string` | Formats dictation history entries for AI context |

### `lib/ai-actions.ts`

Self-contained action definitions. Each action carries its own system prompt directive text — no external lookup table.

**Types**
| Type | Fields |
|------|--------|
| `ActionDefinition` | `{ id: string, label: string, description: string, icon: LucideIcon, requiresTranscript?: boolean, directive: string }` |

- `requiresTranscript` — when `true`, the action is hidden for manual (non-transcription) sessions
- `directive` — the full system prompt text for this action, including tool-calling instructions

**Constants & Functions**
| Export | Description |
|--------|-------------|
| `ACTIONS` | Array of 4 `ActionDefinition`s: `summarize`, `key-points`, `action-items`, `meeting-minutes`. Each carries its own `directive`. |
| `getAction(id)` | Look up action by ID. Returns `ActionDefinition \| undefined`. |
| `getActionIcon(id)` | Get icon component for action ID. Returns `LucideIcon \| undefined`. |
| `getActionsForSession(sessionType)` | Returns actions filtered by session type. Manual sessions exclude actions with `requiresTranscript: true`. |

**Extensibility**: A custom action is just an `ActionDefinition` object with an `id`, `label`, `icon`, and `directive`. No core files need modification — pass custom actions alongside built-ins through the `AIContextProvider`.

### `lib/ai-tools.ts`

Modular tool registry. Each tool is self-contained with schema, executor, undo handler, and effect metadata.

**Types**
| Type | Fields |
|------|--------|
| `ToolCallResult` | `{ id, name, arguments: Record<string, unknown> }` |
| `ExecutedTool` | `{ name, label, detail, observation?, toolCallId?, result?, undoData? }` — `observation` is the text the LLM sees as the tool result during multi-turn chains; `detail` is the human-facing badge |
| `ToolContext` | Discriminated union: `SessionToolContext { scope: "session"; sessionId; currentTitle; currentNote: DbNote \| null; isPinned; segments?; tags?; folderNames?; folderIds?; allowedSessionIds? }` for single-session chats, or `RetrievalToolContext { scope: "retrieval"; allowedSessionIds }` for folder/pinned/all chats. Mutating tools narrow via `requireSessionContext(ctx)`. |
| `requireSessionContext` | `(ctx: ToolContext) → SessionToolContext` | Narrows the union to the session-scoped variant. Throws if called from a retrieval-only chat — that combination is a wiring bug. |
| `ToolKind` | `"read" \| "mutate"` — gates Undo eligibility and the "Session updated" toast |
| `ToolEffect` | `"session-meta" \| "notes" \| "organization" \| "transcript"` — declarative side-effect categories |
| `ToolDefinition` | `{ kind: ToolKind, schema: ChatCompletionTool, execute: (args, ctx) → Promise<ExecutedTool \| null>, undo: (undoData, ctx) → Promise<void>, affects?: ToolEffect[] }` |

**Functions**
| Function | Signature | Description |
|----------|-----------|-------------|
| `registerTool` | `(def: ToolDefinition) → void` | Registers a tool in the global registry |
| `getRegisteredTools` | `() → ChatCompletionTool[]` | Returns every registered tool's schema |
| `getToolsById` | `(toolIds: string[]) → ChatCompletionTool[]` | Returns schemas for specific tool IDs. Per-context tool selection is the caller's job — see `createSessionTools` / `createMultiSessionTools` in `ai-context.ts`. |
| `getToolKind` | `(toolName: string) → ToolKind \| undefined` | Returns the registered tool's `"read"` / `"mutate"` discriminator (used by the chat UI to render the right badge and gate undo eligibility). |
| `getToolEffects` | `(toolNames: string[]) → Set<ToolEffect>` | Collects effect categories from executed tool names. Used by `NoteDetailView` to determine which data to refresh after tool execution. |
| `executeTool` | `(name, args, ctx) → Promise<ExecutedTool \| null>` | Executes a tool by name. Returns `null` if the tool is a no-op (e.g., title unchanged). |
| `captureUndoSnapshot` | `<T>(loader: () => Promise<T>) → Promise<T>` | Helper that loads pre-mutation state for the executor's `undoData`, used by mutating tools so undo restores the prior value. |
| `undoToolCalls` | `(executed, ctx) → Promise<void>` | Reverses tool executions in LIFO order |
| `convertCitationsToSegmentRefs` | `(html, segments) → string` | Replaces citation markers with `<span data-segment-ref>` HTML nodes for Tiptap rendering; markers that don't resolve to `segments` become unlabelled pending pills, and existing pending pills are re-resolved (delegates to `lib/citations/`) |

**Registered Tools**
| Tool Name | Parameters | DB Operations | Effects |
|-----------|-----------|---------------|---------|
| `update_title` | `{ title: string }` | `updateSessionTitle()` | `["session-meta"]` |
| `save_to_notes` | `{ content: string, mode: "replace" \| "append" \| "prepend" \| "find_replace", find?: string }` | `markdownToBasicHtml()` → `convertCitationsToSegmentRefs()` → `saveNote()` (per mode: overwrite / append below / prepend above / surgical substring swap) | `["notes"]` |
| `pin_session` | `{ pinned: boolean }` | `togglePin()` (conditional) | `["session-meta"]` |
| `tag_session` | `{ add: string[], remove?: string[] }` | `getTagByName()` → `createTag()` → `addSessionTag()` / `removeSessionTag()` | `["organization"]` |
| `search_folders` | `{ query?: string }` | `listFolders()` → optional substring filter against folder names + descriptions | `[]` (read-only) |
| `add_session_to_folder` | `{ folder_id: string }` | `findBranchConflicts()` → `dbAddSessionToFolder()` → `getFolderPath()` (returns hierarchical description chain in `result`) | `["organization"]` |
| `search_sessions` | `{ query: string, filters: { folder_id: string \| null, pinned: boolean \| null } \| null, limit?: number }` | Any-word search across session titles, notes, and segment text, best first, one result per session (`searchLibrary`, the shared search in `yapstack-library`). `filters` may be `null` for an unfiltered search; pass an object to restrict by folder and/or pin state. | `[]` (read-only) |
| `search_dictations` | `{ query: string, limit?: number }` | Any-word search across `dictation_history`, best first | `[]` (read-only) |
| `get_session_context` | `{ session_ids: string[], scope: "segments" \| "notes" \| "summary" \| "all" }` | For each id (max 5 per call): `getSession()` + scope-conditional `getSessionSegments()` / `getNote()`. `scope="summary"` is currently always null pending a future summarization step. Errors out-of-scope ids when the chat context carries `allowedSessionIds`. | `[]` (read-only) |
| `replace_in_transcript` | `{ find: string, replace: string, case_sensitive: boolean }` | Iterate `ctx.segments`, build per-segment `EditPlan` (skip deleted/hidden, escape regex, default case-insensitive). Capped at 50 affected segments per call — narrow `find` if you exceed it. Persists via `updateSegmentText()`, preserving each segment's `original_text` snapshot. | `["transcript"]` (refresh transcript views) |

### `lib/ai-prompts.ts`

Prompt assembly. All functions take a `directive: string` (not an action ID) — the caller resolves action to directive before calling.

**Types**
| Type | Fields |
|------|--------|
| `SessionMeta` | `{ title: string, isPinned: boolean, hasNotes: boolean }` |
| `FolderContextLayer` | `{ name: string, description: string }` — hierarchical folder context for multi-session prompts |

**Constants**
| Export | Description |
|--------|-------------|
| `GENERAL_DIRECTIVE` | Default system prompt for freeform chat (no specific action). Describes available tools and when to use them. Used as fallback when no action is selected. |

**Functions**
| Function | Signature | Description |
|----------|-----------|-------------|
| `getSystemPrompt` | `(directive: string, transcriptText, noteText, attachments) → string` | Builds system prompt: directive + citation instruction (if transcript present) + notes guidance + context sections |
| `getSystemPromptWithToolContext` | `(directive: string, transcriptText, noteText, attachments, sessionMeta: SessionMeta) → string` | Extends `getSystemPrompt` with session metadata footer (title, pin state, has notes) |
| `getMultiSessionSystemPrompt` | `(sessionsContext, attachments, folderContext?: FolderContextLayer[]) → string` | Builds multi-session prompt with optional folder context layers |
| `getDictationSystemPrompt` | `(dictationContext, attachments) → string` | Builds system prompt for dictation history AI chat |

### `lib/ai-context.ts`

Context orchestration layer. Provides factory functions to create context sources, tools, and prompt builders for different chat contexts (single session, multi-session, folder, etc.).

**Types**
| Type | Fields |
|------|--------|
| `ContextSource` | `{ id, type: "transcript" \| "notes" \| "sessions" \| "dictation", label, icon: LucideIcon, enabled, toggleable, summary?, assembler: () => Promise<string> }` |
| `AIContextTools` | `{ availableToolIds: string[], getToolContext: (() => Promise<ToolContext>) \| null, contextType?: "session" \| "multi-session" }` |
| `SystemPromptBuilder` | `(directive: string, contextParts: Record<string, string>, attachments: FileAttachment[]) => Promise<string>` — first param is the action's directive text, not an action ID |
| `AIContextValue` | `{ contextKey, sources: ContextSource[], toggleSource, tools: AIContextTools, actions: ActionDefinition[], segments: DbSegment[], buildSystemPrompt: SystemPromptBuilder, isSessionContext, sessionId: string \| null, onToolsExecuted, placeholder: string }` |
| `ListChatContext` | `{ contextKey: string, sources: ContextSource[], tools: AIContextTools, buildSystemPrompt: SystemPromptBuilder, placeholder: string }` |
| `ListContextConfig` | `{ filter: ListFilter, sessions: DbSession[], folders: Folder[] }` |

**Factory Functions**
| Function | Signature | Description |
|----------|-----------|-------------|
| `createSessionSources` | `(sessionId, segmentCount, sessionType) → ContextSource[]` | Transcript + notes sources. Omits transcript source for `"manual"` session type. |
| `createSessionTools` | `(sessionId) → AIContextTools` | All ten tools (`update_title`, `save_to_notes`, `pin_session`, `tag_session`, `search_folders`, `add_session_to_folder`, `search_sessions`, `search_dictations`, `get_session_context`, `replace_in_transcript`) with session-specific `ToolContext` (fetches live session/note/segment state). `contextType: "session"`. |
| `createSessionSystemPromptBuilder` | `(sessionId) → SystemPromptBuilder` | Returns builder that fetches session metadata and calls `getSystemPromptWithToolContext(directive, ...)`. |
| `createMultiSessionSources` | `(sessionIds, count) → ContextSource[]` | Sessions list source (non-toggleable) + notes source (toggleable). |
| `createMultiSessionTools` | `(allowedSessionIds: string[]) → AIContextTools` | Retrieval-only tools (`search_sessions`, `get_session_context`, `search_folders`, `search_dictations`); no mutations because they need a single `sessionId` and applying them at folder scope is ambiguous. `allowedSessionIds` is the load-bearing field — it pins retrieval to the chat's filter (folder / pinned / all) so the model can't reach outside the user's view. `contextType: "multi-session"`. |
| `createMultiSessionSystemPromptBuilder` | `(folderContext?: FolderContextLayer[]) → SystemPromptBuilder` | Returns builder that calls `getMultiSessionSystemPrompt` with optional folder context layers. Ignores directive param (multi-session uses its own fixed prompt). |
| `createDictationSources` | `(entryCount: number) → ContextSource[]` | Dictation history source (non-toggleable). |
| `createDictationTools` | `() → AIContextTools` | Retrieval surface scoped to dictation only — exposes `search_dictations` and nothing else. `allowedSessionIds: []` so any future tool that consults the field fails closed. `contextType: "multi-session"`. |
| `createDictationSystemPromptBuilder` | `() → SystemPromptBuilder` | Returns builder that calls `getDictationSystemPrompt`. |
| `resolveListContext` | `(filter: ListFilter, sessions: DbSession[], folders: Folder[]) → ListChatContext` | Centralizes context resolution for all `ListFilter` types (all, pinned, folder, dictation). Returns contextKey, sources, tools, systemPromptBuilder, and placeholder. |
| `chatContextKey` | Re-exported from `ai.ts` | `(ctx: ChatContext) → string` — context identity for chat messages |

### `components/AIContextProvider.tsx`

**Props**: `contextKey`, `sources: ContextSource[]`, `tools: AIContextTools`, `actions: ActionDefinition[]`, `segments: DbSegment[]`, `buildSystemPrompt: SystemPromptBuilder`, `isSessionContext`, `sessionId: string | null`, `onToolsExecuted`, `placeholder?: string`, `children`

**Hook**: `useAIContext() → AIContextValue | null` — accesses the nearest `AIContextProvider`'s value via React context.

The provider manages source toggle state (users can enable/disable transcript and notes independently) and passes the assembled `AIContextValue` to `FloatingChatBar` and other consumers.

### `components/FloatingChatBar.tsx`

The main AI chat interface. Positioned as a floating overlay inside the notes pane via Radix Collapsible. Delegates chat logic to `useChatMessages` hook and input UI to `ChatInputBar`.

### `hooks/useChatMessages.ts`

```typescript
function useChatMessages(
  ctx: AIContextValue | null,
  input: string,
  setInput: (value: string) => void,
  attachments: FileAttachment[],
  setIsExpanded: (value: boolean) => void,
): UseChatMessagesReturn
```

Returns `{ messages, isStreaming, undoState, handleSend, handleUndo, handleClearChat }`. Manages the full chat lifecycle: loading messages from DB, streaming with tool calls, executing tools with undo (10s timeout), and DB persistence. Auto-aborts on unmount.

`handleSend(actionDef?: ActionDefinition)` resolves `directive` from `actionDef.directive` or falls back to `GENERAL_DIRECTIVE`. Passes directive to `buildSystemPrompt(directive, contextParts, attachments)`.

### `components/chat/ChatInputBar.tsx`

Input component extracted from `FloatingChatBar`. Handles textarea auto-resize, file attachment (500KB limit), actions popover, context/model pills, and keyboard shortcuts (Enter to send, Shift+Enter for newline).

### `components/chat/ContextPill.tsx`

Toggleable pill showing context source status (transcript, notes). Static display if `onToggle` not provided; toggleable button with conditional styling otherwise.

### `components/chat/ModelPickerPill.tsx`

Popover-based model selector. Groups models by provider, shows recommended models, integrates with app store AI settings.

### `lib/db.ts` — Types & Chat Message Functions

**Type aliases**
| Type | Definition |
|------|-----------|
| `SessionStatus` | `"recording" \| "completed"` |
| `SessionType` | `"manual" \| "transcription"` (matches the `sessions.session_type` DB column) |

These replace raw strings in `DbSession.status` and `DbSession.session_type` respectively.

**Chat message functions**
| Function | Signature | Description |
|----------|-----------|-------------|
| `insertChatMessage` | `(msg: DbChatMessage) → Promise<void>` | Insert new message. `DbChatMessage` has `context_key` and nullable `session_id`. |
| `getChatMessages` | `(contextKey: string) → Promise<DbChatMessage[]>` | Get all messages for a context key, ordered by created_at ASC |
| `updateChatMessageContent` | `(id, content) → Promise<void>` | Update message content (used for streaming finalization and undo) |
| `deleteChatMessages` | `(contextKey: string) → Promise<void>` | Delete all messages for a context key |
| `getNotesForSessions` | `(sessionIds: string[]) → Promise<SessionWithNote[]>` | Get sessions with their notes for multi-session context assembly |

**Dictation history functions**
| Function | Signature | Description |
|----------|-----------|-------------|
| `insertDictationHistory` | `(entry: DbDictationHistory) → Promise<void>` | Insert new dictation history entry |
| `listDictationHistory` | `(limit?: number) → Promise<DbDictationHistory[]>` | List entries ordered by created_at DESC |
| `deleteDictations` | `(ids: string[]) → Promise<void>` | Delete these entries. The store deletes their audio first |
| `listDictationAudio` | `(id: string \| null) → Promise<{ id, path }[]>` | One entry, or with null all, with the audio file to delete along with each |
| `updateDictationHistorySessionId` | `(id: string, sessionId: string) → Promise<void>` | Correlate entry with a session (for WAV linkage) |

---

## Keyboard Shortcuts Frontend API

### `lib/shortcuts.ts`

**Types**
| Type | Definition |
|------|-----------|
| `ShortcutCategory` | `"Recording" \| "Navigation" \| "Editor" \| "General" \| "Dictation"` |
| `ShortcutDefinition` | `{ id: string, label: string, description: string, category: ShortcutCategory, defaultBinding: string, isGlobal?: boolean, isDictation?: boolean }` |

**Constants**
| Export | Description |
|--------|-------------|
| `SHORTCUT_CATEGORIES` | Array of 5 `ShortcutCategory` values |
| `SHORTCUTS` | Array of 17 `ShortcutDefinition` objects (4 global, 13 in-app) |
| `SHORTCUT_MAP` | `Map<string, ShortcutDefinition>` for fast lookup by ID |
| `shortcutCaptureActive` | `{ current: boolean }` — shared ref to suppress shortcuts during rebinding |
| `CODE_TO_KEY` | `Record<string, string>` — maps `e.code` to display key |
| `MODIFIER_CODES` | `Set<string>` — filter out modifier-only presses |

**Functions**
| Function | Signature | Description |
|----------|-----------|-------------|
| `getBinding` | `(id: string, overrides: Record<string, string>) → string` | Returns user override or default binding for a shortcut ID |
| `eventToBinding` | `(e: KeyboardEvent) → string \| null` | Converts KeyboardEvent to `"mod+shift+k"` format (in-app shortcuts) |
| `eventToGlobalBinding` | `(e: KeyboardEvent) → string \| null` | Converts KeyboardEvent to `"CommandOrControl+Shift+N"` format (Tauri global shortcuts) |

### `hooks/useKeyboardShortcuts.ts`

```typescript
export function useKeyboardShortcuts(): void
```

In-app shortcuts via capture-phase `keydown` listener. Mounted in `AppLayout`. Leaves Escape to an open menu, popover, dialog, select or command palette, so it closes that first. Skips when `shortcutCaptureActive.current` is true or when input/textarea/contenteditable is focused. 12 in-app actions: command-palette, toggle-sidebar, open-settings, go-back, filter-all, filter-pinned, new-note, stop-recording, toggle-chat, pin-session, delete-session.

### `hooks/useGlobalShortcuts.ts`

```typescript
export function useGlobalShortcuts(): void
```

Global shortcuts via `@tauri-apps/plugin-global-shortcut`. Mounted in `App.tsx`. Subscribes to both `shortcutBindings` and `dictation.slots` — re-registers all bindings when either changes. `buildGlobalBindingMap()` merges static global shortcuts with dynamic dictation slot bindings. Dictation shortcuts dispatch `yapstack:dictation-start` (Pressed) / `yapstack:dictation-stop` (Released) events with `{ slotId }` detail. Toggle mode uses module-level `toggleActiveSlots: Set<string>` to track active toggle dictation sessions. Listens for `yapstack:dictation-idle` to clean up toggle state.

### `hooks/useDictation.ts`

```typescript
export function useDictation(): void
```

Voice dictation lifecycle (hold-to-talk or toggle mode). Mounted in `App.tsx` (main window only). Manages state machine: `idle → recording → transcribing → processing → done → idle`, plus a `cancelling` branch reachable from any non-idle phase via `yapstack:dictation-cancel`. Listens for `yapstack:dictation-start`, `yapstack:dictation-stop`, and `yapstack:dictation-cancel` custom events. On start: spins up a live transcription against a synthetic per-dictation session id so backfill, VAD chunking, and the streaming session WAV all reuse the live pipeline. On stop: waits for the loop's `session-part-ready` event to surface the finalized part path (WAV or MP3 per `audioExportFormat`), persists it to `dictation_history`, optionally runs AI post-processing, then routes output per `slot.outputAction`. The captured audio file is preserved regardless of Output action — only an explicit cancel deletes it. On cancel: aborts in-flight AI, stops live transcription, deletes the finalized part via `delete_audio_files`, suppresses Output action and Dictation history write — see ARCHITECTURE.md § "Cancellation". Registers Escape as a Global hotkey (via `@tauri-apps/plugin-global-shortcut`) for the lifetime of a non-idle Dictation; the hotkey dispatches `yapstack:dictation-cancel`. Picks where each dictation shows as it starts (`chooseDictationSurface`: the notch's wings on a notched display, else the dictation pill) and drives that surface. Includes no-input detection (3s timer → `"no-input"` bubble state). Correlates parts to dictation entries via the synthetic session id on the `session-part-ready` event.

### `hooks/useInsightController.ts`

```typescript
export function useInsightController(): void
```

Live insights for the surfaces that show them. Writes their picks to the store: `insight:change-active` and `insight:hide-request` to the runtime Current Insight only, `insight:place` to the runtime `insightPlacement`. Shows the torn-off Insight card while insights are live and torn off, seeding its first position top-right on a Mac and right of centre above a Windows taskbar, and pushes it `insight:state` whenever what it draws changes or it asks. `insightView(state)` is the projection both this hook and `useAmbientFeed` send. Mounted in `App.tsx` (`MainApp`).

### `hooks/useTrayEvents.ts`

```typescript
export function useTrayEvents(): void
```

Listens for tray menu Tauri events: `tray:new-session` (with backfill seconds payload), `tray:new-session-all` (max available buffer), `tray:stop-session`. Guards: engine must be ready, capture must be active, no active session for new-session events. Mounted in `AppLayout`.

---

## Dictation Frontend Types

### `stores/appStore.ts`

**Types**
| Type | Definition |
|------|-----------|
| `DictationActivationMode` | `"hold" \| "toggle"` |
| `DictationOutputAction` | `"paste" \| "clipboard" \| "new-note"` |
| `DictationSlot` | `{ id: string, name: string, enabled: boolean, aiEnabled: boolean, prompt: string, outputAction: DictationOutputAction }` |
| `DictationSettings` | `{ enabled: boolean, slots: DictationSlot[], activationMode: DictationActivationMode }` |

**Defaults**
| Export | Value |
|--------|-------|
| `DEFAULT_DICTATION_SLOTS` | `[{ id: "1", name: "Raw Dictation", enabled: true, aiEnabled: false, prompt: "", outputAction: "paste" }]` |
| `DEFAULT_DICTATION_SETTINGS` | `{ enabled: true, slots: DEFAULT_DICTATION_SLOTS, activationMode: "hold" }` |

### `lib/utils.ts`

**Functions**
| Function | Signature | Description |
|----------|-----------|-------------|
| `formatShortcutDisplay` | `(binding: string) → string` | Converts `"mod+shift+n"` to platform-specific display (⌘⇧N on macOS, Ctrl+Shift+N on Windows) |
