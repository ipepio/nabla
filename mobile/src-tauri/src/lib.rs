//! Client-only. No desktop supervisor, account settings, MCP, local workspaces or inbound grants.
mod device;
mod phone_catalog;
mod position;
mod preferences;
#[cfg(target_os = "ios")]
mod speech;
// Share the desktop catalog and inference code without depending on the desktop application.
#[cfg(target_os = "ios")]
#[path = "../../../src-tauri/src/voice/mod.rs"]
mod voice;

use device::Device;
use nabla_remote::{ClientAction, Events, Remote};
use preferences::MobileSettings;
use serde_json::{Value, json};
use std::sync::Arc;
use tauri::{Emitter, Manager, State};

async fn worker<T: Send + 'static>(
    f: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(f)
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn remote_client(
    device: State<'_, Arc<Device>>,
    remote: State<'_, Remote>,
    action: ClientAction,
) -> Result<Value, String> {
    device.authorized()?;
    let output = remote.client(action).await?;
    device.authorized()?;
    Ok(output)
}

#[tauri::command]
fn mobile_settings(device: State<'_, Arc<Device>>) -> Result<MobileSettings, String> {
    device.read()
}
#[tauri::command]
async fn save_mobile_settings(
    device: State<'_, Arc<Device>>,
    settings: MobileSettings,
) -> Result<(), String> {
    let device = Arc::clone(device.inner());
    worker(move || device.save(settings)).await
}
#[tauri::command]
async fn mobile_authenticate() -> Result<(), String> {
    worker(|| {
        device::request(0)
            .then_some(())
            .ok_or_else(|| "Device authentication failed".into())
    })
    .await
}
#[tauri::command]
async fn mobile_notify(device: State<'_, Arc<Device>>) -> Result<(), String> {
    let device = Arc::clone(device.inner());
    worker(move || device.notify()).await
}

#[tauri::command]
async fn mobile_position(
    device: State<'_, Arc<Device>>,
    last: State<'_, Arc<position::LastWorkspace>>,
    save: bool,
    position: Option<position::Position>,
) -> Result<Option<position::Position>, String> {
    let device = Arc::clone(device.inner());
    let last = Arc::clone(last.inner());
    worker(move || {
        device.authorized()?;
        last.access(save, position)
    })
    .await
}

#[cfg(target_os = "ios")]
#[tauri::command]
fn mobile_haptic(device: State<'_, Arc<Device>>) -> Result<(), String> {
    device.haptic()
}

#[cfg(target_os = "ios")]
#[tauri::command]
fn mobile_level(device: State<'_, Arc<Device>>) -> Result<u32, String> {
    device.level()
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let builder = tauri::Builder::default();
    #[cfg(mobile)]
    let builder = builder.plugin(tauri_plugin_barcode_scanner::init());
    #[cfg(target_os = "ios")]
    let builder = builder.invoke_handler(tauri::generate_handler![
        remote_client,
        mobile_settings,
        save_mobile_settings,
        mobile_authenticate,
        mobile_notify,
        mobile_position,
        mobile_haptic,
        mobile_level,
        speech::voice_list_models,
        speech::voice_download_model,
        speech::voice_cancel_download,
        speech::voice_delete_model,
        speech::voice_record_start,
        speech::voice_record_cancel,
        speech::voice_record_stop_and_transcribe,
        speech::voice_synthesize_segment,
    ]);
    #[cfg(not(target_os = "ios"))]
    let builder = builder.invoke_handler(tauri::generate_handler![
        remote_client,
        mobile_settings,
        save_mobile_settings,
        mobile_authenticate,
        mobile_notify,
        mobile_position
    ]);
    builder
        .setup(|app| {
            let dir = app.path().app_data_dir()?;
            let device = Arc::new(Device::new(dir.join("settings.json")));
            app.manage(Arc::clone(&device));
            app.manage(Arc::new(position::LastWorkspace::new(
                dir.join("last-workspace.json"),
            )));
            #[cfg(target_os = "ios")]
            app.manage(Arc::new(speech::Speech::new(app.path().app_cache_dir()?)));
            let handle = app.handle().clone();
            let sink = Arc::new(
                move |peer: nabla_remote::EndpointId, update: nabla_remote::Update| {
                    if device.authorized().is_err() {
                        return;
                    }
                    let _ = handle.emit_to(
                        "main",
                        "remote-event",
                        json!({"peerId":peer,"update":update}),
                    );
                },
            );
            app.manage(Remote::new(dir, None, Events::default(), sink));
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("error running Nabla mobile");
}
