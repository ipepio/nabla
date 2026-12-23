//! Embedded local CPU voice capabilities (TTS & STT) for Nabla.
//!
//! - `catalog`: Curated & custom model catalog under `<data_dir>/models/{tts,stt}/<model-id>/`
//! - `download`: Streaming HTTPS downloader with progress events & cancellation
//! - `g2p`: Pure-Rust Spanish/English IPA phonemizer for Kokoro-82M
//! - `tts`: In-process Kokoro-82M ONNX synthesis (`ort`)
//! - `stt`: In-process Moonshine ONNX transcription (`ort`)

pub mod catalog;
pub mod download;
#[cfg(feature = "local-voice")]
pub mod g2p;
#[cfg(feature = "local-voice")]
pub mod parakeet;
#[cfg(all(feature = "local-voice", not(target_os = "ios")))]
pub mod phonon;
#[cfg(all(feature = "local-voice", not(target_os = "ios")))]
pub mod recorder;
#[cfg(feature = "local-voice")]
pub mod stt;
#[cfg(feature = "local-voice")]
pub mod tts;
#[cfg(feature = "local-voice")]
pub mod whisper;

#[cfg(feature = "local-voice")]
use ort::environment::Environment;
#[cfg(feature = "local-voice")]
use std::sync::OnceLock;

#[cfg(feature = "local-voice")]
static ORT_ENV: OnceLock<Environment> = OnceLock::new();

/// Process-wide singleton ONNX Runtime environment shared by STT and TTS
/// (ORT allows only one Environment per process).
#[cfg(feature = "local-voice")]
pub fn shared_ort_env() -> Result<Environment, String> {
    if let Some(env) = ORT_ENV.get() {
        return Ok(env.clone());
    }
    let env = ort::init()
        .build()
        .map_err(|e| format!("failed to initialize ONNX Runtime: {e}"))?;
    let _ = ORT_ENV.set(env.clone());
    Ok(ORT_ENV.get().cloned().unwrap_or(env))
}

#[cfg(not(target_os = "ios"))]
pub use catalog::{
    CustomVoiceModelDraft, HostHardwareInfo, VoiceModelEntry, delete_model, detect_host_hardware,
    find_model_spec, import_custom_model, list_catalog,
};
pub use download::{DownloadSink, VoiceDownloadManager, VoiceDownloadProgress};

#[cfg(all(feature = "local-voice", not(target_os = "ios")))]
pub use recorder::VoiceRecorderState;
#[cfg(feature = "local-voice")]
pub use stt::{VoiceSttEngine, VoiceTranscribeResult};
#[cfg(feature = "local-voice")]
pub use tts::{VoiceSynthesizeResult, VoiceTtsEngine};

#[cfg(not(feature = "local-voice"))]
mod disabled {
    use std::path::Path;

    const DISABLED_ERR: &str =
        "Local voice runtime is disabled in this build (compile with --features local-voice).";

    #[derive(Debug, Clone, serde::Serialize)]
    #[serde(rename_all = "camelCase")]
    pub struct VoiceTranscribeResult {
        pub text: String,
        pub duration_ms: u64,
    }

    #[derive(Debug, Clone, serde::Serialize)]
    #[serde(rename_all = "camelCase")]
    pub struct VoiceSynthesizeResult {
        pub wav_base64: String,
        pub sample_rate: u32,
        pub duration_ms: u64,
    }

    #[derive(Default)]
    pub struct VoiceSttEngine;

    impl VoiceSttEngine {
        pub fn new() -> Self {
            Self
        }

        pub fn evict(&self, _model_id: &str) {}

        pub fn transcribe_pcm(
            &self,
            _data_dir: &Path,
            _model_id: &str,
            _pcm_base64: &str,
            _sample_rate: u32,
        ) -> Result<VoiceTranscribeResult, String> {
            Err(DISABLED_ERR.to_string())
        }

        pub fn transcribe_samples(
            &self,
            _data_dir: &Path,
            _model_id: &str,
            _samples: &[f32],
            _sample_rate: u32,
        ) -> Result<VoiceTranscribeResult, String> {
            Err(DISABLED_ERR.to_string())
        }
    }

    #[derive(Default)]
    pub struct VoiceTtsEngine;

    impl VoiceTtsEngine {
        pub fn new() -> Self {
            Self
        }

        pub fn evict(&self, _model_id: &str) {}

        pub fn synthesize(
            &self,
            _data_dir: &Path,
            _model_id: &str,
            _voice_id: &str,
            _text: &str,
            _speed: f32,
            _language: Option<&str>,
        ) -> Result<VoiceSynthesizeResult, String> {
            Err(DISABLED_ERR.to_string())
        }
    }

    #[derive(Default)]
    pub struct VoiceRecorderState;

    impl VoiceRecorderState {
        pub fn new() -> Self {
            Self
        }

        pub fn start(&self) -> Result<(), String> {
            Err(DISABLED_ERR.to_string())
        }

        pub fn stop(&self) -> Result<(Vec<f32>, u32), String> {
            Err(DISABLED_ERR.to_string())
        }

        pub fn cancel(&self) {}
    }
}

#[cfg(not(feature = "local-voice"))]
pub use disabled::{
    VoiceRecorderState, VoiceSttEngine, VoiceSynthesizeResult, VoiceTranscribeResult,
    VoiceTtsEngine,
};
