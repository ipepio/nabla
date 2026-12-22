//! Client-only. No desktop supervisor, account settings, MCP, local workspaces or inbound grants.
use nabla_remote::{ClientAction, Events, Remote};
use serde_json::{Value, json};
use std::sync::Arc;
use tauri::{Emitter, Manager, State};

#[tauri::command]
async fn remote_client(remote: State<'_, Remote>, action: ClientAction) -> Result<Value, String> {
    remote.client(action).await
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let builder = tauri::Builder::default();
    #[cfg(mobile)]
    let builder = builder.plugin(tauri_plugin_barcode_scanner::init());
    builder
        .setup(|app| {
            let handle = app.handle().clone();
            let sink = Arc::new(
                move |peer: nabla_remote::EndpointId, update: nabla_remote::Update| {
                    let _ = handle.emit_to(
                        "main",
                        "remote-event",
                        json!({"peerId":peer,"update":update}),
                    );
                },
            );
            app.manage(Remote::new(
                app.path().app_data_dir()?,
                None,
                Events::default(),
                sink,
            ));
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![remote_client])
        .run(tauri::generate_context!())
        .expect("error running Nabla mobile");
}
