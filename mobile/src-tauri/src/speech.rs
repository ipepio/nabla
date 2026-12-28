//! iPhone speech runs locally. Only IDs from our mobile subset are accepted;
//! no arbitrary paths, URLs, custom model imports or mobile-to-host audio calls.
use crate::{
    device::Device,
    phone_catalog::specs,
    preferences::stt_supported,
    voice::{self, catalog},
};
use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
};
use tauri::{Emitter, State};

unsafe extern "C" {
    fn nabla_recording_ticket() -> u32;
    fn nabla_record(ticket: u32) -> bool;
    fn nabla_cancel();
    fn nabla_finish(dst: *mut f32, capacity: u32, rate: *mut u32) -> u32;
}

pub struct Speech {
    dir: PathBuf,
    downloads: Arc<voice::VoiceDownloadManager>,
    stt: voice::VoiceSttEngine,
    tts: voice::VoiceTtsEngine,
    // Serialize model operations: in particular, never evict a running session.
    operation: Mutex<()>,
    recording: Mutex<Option<String>>,
}
impl Speech {
    pub fn new(dir: PathBuf) -> Self {
        Self {
            dir,
            downloads: Arc::new(voice::VoiceDownloadManager::new()),
            stt: Default::default(),
            tts: Default::default(),
            operation: Mutex::new(()),
            recording: Mutex::new(None),
        }
    }
    fn catalog(&self) -> Vec<catalog::VoiceModelEntry> {
        let active = self.downloads.active_ids();
        let mut host = catalog::detect_host_hardware();
        host.recommended_stt_id = "moonshine-tiny-es".into();
        specs()
            .map(|spec| catalog::inspect_model(&self.dir, &spec, &active, &host))
            .collect()
    }
    fn ready(&self, id: &str, pack: Option<&str>) -> Result<(), String> {
        // A pack download marks the entire model as downloading in the UI.
        // Check the required files, not that transient flag, for inference.
        let ready = specs().find(|s| s.id == id).is_some_and(|s| {
            let root = catalog::model_dir(&self.dir, s.kind, id);
            let present = |name: &str, bytes: u64| {
                root.join(name)
                    .metadata()
                    .is_ok_and(|m| m.is_file() && m.len() == bytes)
            };
            s.files.iter().all(|f| present(&f.rel_path, f.approx_bytes))
                && pack.is_none_or(|p| {
                    s.voices
                        .iter()
                        .any(|v| v.id == p && present(&v.rel_path, v.approx_bytes))
                })
        });
        if ready {
            Ok(())
        } else {
            Err("Download and select a compatible offline model and voice first".into())
        }
    }
    fn guard(&self) -> Result<std::sync::MutexGuard<'_, ()>, String> {
        self.operation
            .try_lock()
            .map_err(|_| "Another voice operation is running".into())
    }
}

#[tauri::command]
pub fn voice_list_models(
    device: State<'_, Arc<Device>>,
    speech: State<'_, Arc<Speech>>,
) -> Result<Vec<catalog::VoiceModelEntry>, String> {
    device.authorized()?;
    Ok(speech.catalog())
}

#[tauri::command]
pub fn voice_download_model(
    app: tauri::AppHandle,
    device: State<'_, Arc<Device>>,
    speech: State<'_, Arc<Speech>>,
    model_id: String,
    voice_ids: Option<Vec<String>>,
) -> Result<(), String> {
    device.authorized()?;
    let _operation = speech.guard()?;
    let spec = specs()
        .find(|s| s.id == model_id)
        .ok_or("Unknown mobile model")?;
    let voices = voice_ids.unwrap_or_default();
    if voices.len() > spec.voices.len()
        || voices
            .iter()
            .any(|id| !spec.voices.iter().any(|v| &v.id == id))
    {
        return Err("Unsupported voice pack".into());
    }
    let sink: voice::DownloadSink = Arc::new(move |progress: &voice::VoiceDownloadProgress| {
        let _ = app.emit_to("main", "voice-download-progress", progress);
    });
    speech
        .downloads
        .start_download(speech.dir.clone(), spec, voices, sink)
}

#[tauri::command]
pub fn voice_cancel_download(
    device: State<'_, Arc<Device>>,
    speech: State<'_, Arc<Speech>>,
    model_id: String,
) -> Result<bool, String> {
    device.authorized()?;
    Ok(speech.downloads.cancel(&model_id))
}
#[tauri::command]
pub fn voice_delete_model(
    device: State<'_, Arc<Device>>,
    speech: State<'_, Arc<Speech>>,
    model_id: String,
    voice_id: Option<String>,
) -> Result<bool, String> {
    device.authorized()?;
    let _operation = speech.guard()?;
    if !specs().any(|s| {
        s.id == model_id
            && voice_id
                .as_ref()
                .is_none_or(|id| s.voices.iter().any(|v| &v.id == id))
    }) {
        return Err("Unsupported model or pack".into());
    }
    if speech.downloads.active_ids().contains(&model_id) {
        return Err("Cancel the download before deleting".into());
    }
    speech.stt.evict(&model_id);
    speech.tts.evict(&model_id);
    catalog::delete_model(&speech.dir, &model_id, voice_id.as_deref())
}

#[tauri::command]
pub async fn voice_record_start(
    device: State<'_, Arc<Device>>,
    speech: State<'_, Arc<Speech>>,
) -> Result<(), String> {
    // SAFETY: scalar atomic. Capture before queuing work, so cancel also invalidates
    // a start that has not yet reached the worker or the permission request.
    let ticket = unsafe { nabla_recording_ticket() };
    let id = device.authorized()?.voice.stt_model;
    if !stt_supported(&id) {
        return Err("Select an offline STT model".into());
    }
    speech.ready(&id, None)?;
    let speech = Arc::clone(speech.inner());
    super::worker(move || {
        let mut recording = speech.recording.try_lock().map_err(|_| "Microphone busy")?;
        if recording.is_some() {
            return Err("Already recording".into());
        }
        // SAFETY: native capture owns its bounded buffer and the permission prompt.
        if !unsafe { nabla_record(ticket) } {
            return Err("Microphone unavailable or permission denied".into());
        }
        *recording = Some(id);
        Ok(())
    })
    .await
}

#[tauri::command]
pub async fn voice_record_cancel(speech: State<'_, Arc<Speech>>) -> Result<(), String> {
    let speech = Arc::clone(speech.inner());
    super::worker(move || {
        // SAFETY: no pointers; always allow discard even after the app locks.
        unsafe { nabla_cancel() };
        speech
            .recording
            .lock()
            .map_err(|_| "Microphone unavailable")?
            .take();
        Ok(())
    })
    .await
}

#[tauri::command]
pub async fn voice_record_stop_and_transcribe(
    device: State<'_, Arc<Device>>,
    speech: State<'_, Arc<Speech>>,
) -> Result<voice::VoiceTranscribeResult, String> {
    let device = Arc::clone(device.inner());
    let speech = Arc::clone(speech.inner());
    super::worker(move || {
        let mut recording = speech
            .recording
            .lock()
            .map_err(|_| "Microphone unavailable")?;
        let id = recording.take().ok_or("Not recording")?;
        let mut samples = vec![0.0f32; 96_000 * 30];
        let mut rate = 0u32;
        // SAFETY: synchronous copy, both buffers live through the call; capacity in floats.
        let n =
            unsafe { nabla_finish(samples.as_mut_ptr(), samples.len() as u32, &mut rate) } as usize;
        drop(recording);
        if n == 0 || n > samples.len() || !(8000..=96000).contains(&rate) {
            return Err("Recording interrupted".into());
        }
        device.authorized()?;
        let _operation = speech.guard()?;
        speech.ready(&id, None)?;
        let result = speech
            .stt
            .transcribe_samples(&speech.dir, &id, &samples[..n], rate)?;
        device.authorized()?;
        Ok(result)
    })
    .await
}

#[tauri::command]
pub async fn voice_synthesize_segment(
    device: State<'_, Arc<Device>>,
    speech: State<'_, Arc<Speech>>,
    text: String,
    model_id: Option<String>,
    voice_id: Option<String>,
    speed: Option<f32>,
    language: Option<String>,
) -> Result<voice::VoiceSynthesizeResult, String> {
    let prefs = device.authorized()?.voice;
    let id = model_id.unwrap_or(prefs.tts_model);
    let pack = voice_id.unwrap_or(prefs.tts_voice);
    let speed = speed.unwrap_or(prefs.tts_speed);
    if pack.is_empty()
        || !crate::phone_catalog::valid_selection(&id, &pack)
        || !(0.5..=2.0).contains(&speed)
        || text.len() > 8192
    {
        return Err("Unsupported voice or segment".into());
    }
    let speech = Arc::clone(speech.inner());
    let device = Arc::clone(device.inner());
    super::worker(move || {
        let _operation = speech.guard()?;
        speech.ready(&id, Some(&pack))?;
        let result =
            speech
                .tts
                .synthesize(&speech.dir, &id, &pack, &text, speed, language.as_deref())?;
        device.authorized()?;
        Ok(result)
    })
    .await
}
