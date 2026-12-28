use super::context;
use super::session_index::ensure_session_in_workspace;
use super::model_switch::{align_acp_live, align_core_live, reload_core_session_sync};
use super::providers_api::{catalog_path, credentials_path, models_path};
use super::session_info::resolve_session_model_pair;
use super::workspaces::workspace_by_id;
use super::{AppState, display_err, settings_file};
use crate::file_input::FileAttachment;
use crate::image_input::{ImageAttachment, PromptImage};
use crate::pdf_input::PdfAttachment;
use crate::process::ProcessManager;
use crate::rpc::RuntimeStatus;
use crate::store::{SessionModelPair, SessionRow, Store};
use crate::{file_input, image_input, settings};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tauri::State;

/// Sends a prompt to the session's pi process. The answer that matters is the
/// forwarded event stream (S6); this only reports that pi accepted the request.
///
/// S1-S2 of `odd/tasks/composer-image-input.md`: `images` are pi's own
/// `ImageContent` payloads. They are bounded and normalized here (never trusted
/// from the webview) and the model is asked whether it accepts image input before
/// anything is sent, because a silent model switch is exactly what the feature
/// refuses.
#[tauri::command]
pub async fn send_prompt(
    state: State<'_, AppState>,
    tasks: State<'_, crate::tasks::Service>,
    workspace_id: i64,
    session_id: i64,
    text: String,
    images: Option<Vec<PromptImage>>,
) -> Result<(), String> {
    let store = state.store.clone();
    let runtime = state.runtime.clone();
    let acp = state.acp.clone();
    let config_dir = state.config_dir.clone();
    let task_service = tasks.inner().clone();
    let active_session_path = Arc::clone(&state.active_session_path);
    let mcp_endpoint = state.mcp_endpoint.clone();
    let mcp_registration = Arc::clone(&state.mcp_registration);
    let models_file = models_path(&state);
    let catalog_file = catalog_path(&state);
    let credentials_file = credentials_path(&state);
    let memory = state.memory.clone();
    let data_dir = state.data_dir.clone();

    tauri::async_runtime::spawn_blocking(move || {
        let paths = ImageCapabilityPaths {
            config_dir: &config_dir,
            models: &models_file,
            catalog: &catalog_file,
            credentials: &credentials_file,
        };
        let (row, pair, images) = prepare_prompt(
            &store,
            &paths,
            workspace_id,
            session_id,
            &text,
            &images.unwrap_or_default(),
        )?;
        if row.is_task() {
            if !images.is_empty() {
                return Err("Task follow-ups accept text only".into());
            }
            return super::tasks::host(&task_service)?.follow_up(session_id, text);
        }
        let key = session_id.to_string();
        if let Ok(mut guard) = active_session_path.lock() {
            *guard = Some(PathBuf::from(&row.pi_session_path));
        }

        // v8: routing belongs to the session, not to the selector. A global model
        // change must never move an existing conversation to another engine.
        if let Some(agent_id) = crate::acp::catalog::acp_agent_id(&pair.provider) {
            let workspace = workspace_by_id(&store, workspace_id)?;
            // A core child and an ACP child must never write the same JSONL at once.
            let _ = runtime.stop_and_wait(&key);
            let live = align_acp_live(&store, &acp, &config_dir, &key, &row, &pair)?;
            if !live {
                let effort = settings::load(&settings_file(&config_dir))
                    .ok()
                    .and_then(|s| s.thinking().map(str::to_string));
                let wire_model = crate::acp::catalog::resolve_wire_model(
                    agent_id,
                    &pair.model,
                    effort.as_deref(),
                );
                acp.spawn_session(crate::acp::AcpSpawnRequest {
                    session_key: &key,
                    agent_id,
                    model_id: &wire_model,
                    effort: effort.as_deref(),
                    cwd: Path::new(&workspace.path),
                    transcript_path: PathBuf::from(&row.pi_session_path),
                    mcp: mcp_endpoint.as_ref(),
                })?;
            }
            let img_pairs = images
                .into_iter()
                .map(|img| (img.data, img.mime_type))
                .collect();
            let _ = store.touch_session(session_id);
            let _ = store.touch_workspace(workspace_id);
            return acp.send_prompt(&key, text, img_pairs);
        }

        // Returning to a core Nabla model after ACP wrote turns (or if session started on ACP):
        // reload the core process on the updated Pi v3 JSONL so it inherits the full conversation.
        if acp.has_session(&key) {
            acp.stop_session(&key);
        }
        let dirty = acp.take_dirty_for_core(&key);
        if dirty
            || runtime.status(&key).is_none()
            || !align_core_live(&store, &runtime, &key, &row, &pair)?
        {
            reload_core_session_sync(
                &store,
                &runtime,
                &config_dir,
                &mcp_registration,
                workspace_id,
                session_id,
                &pair.provider,
                &pair.model,
            )?;
        }

        let turn = CoreTurn {
            text,
            images,
            recall: Some((&data_dir, &memory)),
        };
        send_core_prompt(&store, &paths, &runtime, &row, &pair, turn)
    })
    .await
    .map_err(|err| format!("send_prompt task failed: {err}"))?
}

/// S1 of `composer-image-input.md`: reads one image the human picked or dropped.
///
/// The format comes from the bytes and the file is bounded before it is read
/// (`image_input::read_image_attachment`), so this is the only path a filesystem
/// path a webview produced turns into image data.
#[tauri::command]
pub fn read_image_attachment(path: String) -> Result<ImageAttachment, String> {
    image_input::read_image_attachment(Path::new(&path)).map_err(display_err)
}

/// S3 of `composer-tools-pdf.md`: extracts one PDF the human picked or dropped,
/// locally and page by page (`pdf_input::read_pdf_attachment`).
///
/// The bounds — file size, page count, extracted characters, elapsed time — and
/// the argv-only child live in that module, so this is the only path a filesystem
/// path a webview produced becomes document text, and it answers text rather than
/// the PDF's bytes.
#[tauri::command]
pub async fn read_pdf_attachment(path: String) -> Result<PdfAttachment, String> {
    tauri::async_runtime::spawn_blocking(move || {
        crate::pdf_input::read_pdf_attachment(Path::new(&path)).map_err(display_err)
    })
    .await
    .map_err(|err| format!("pdf task failed: {err}"))?
}

/// Reads and classifies any regular file the human picked or dropped for the
/// composer: inline images, extracted PDFs, office/text files, or path-backed
/// binary references.
#[tauri::command]
pub async fn read_file_attachment(path: String) -> Result<FileAttachment, String> {
    tauri::async_runtime::spawn_blocking(move || {
        file_input::read_file_attachment(Path::new(&path)).map_err(display_err)
    })
    .await
    .map_err(|err| format!("attachment task failed: {err}"))?
}

/// The files the image-capability preflight reads. Grouped so the helper that
/// sends a prompt keeps a readable argument list.
pub(super) struct ImageCapabilityPaths<'a> {
    /// `settings.json`: the persisted provider/model a non-live session would use.
    pub(super) config_dir: &'a Path,
    /// pi's `models.json`, with the models it declares.
    pub(super) models: &'a Path,
    /// pi's cached catalogue, which `models.json` alone does not cover.
    pub(super) catalog: &'a Path,
    /// pi's credentials: a catalogue-only provider counts only once signed in.
    pub(super) credentials: &'a Path,
}

/// S2: what a model that is really running says about image input.
///
/// pi is asked (`get_state`) instead of being assumed: the model of a live session
/// may have been switched in the composer, and the persisted pair would then name
/// a different capability. `None` means "this pi does not say" — the caller falls
/// back to the catalogue — not "text only".
fn live_model_accepts_images(runtime: &ProcessManager, key: &str) -> Option<bool> {
    let status = runtime.status(key)?.status;
    if !matches!(status, RuntimeStatus::Ready | RuntimeStatus::Running) {
        return None;
    }
    let response = runtime
        .send(key, "get_state", serde_json::Map::new())
        .ok()?;
    if !response.success {
        return None;
    }
    let model = response.data.as_ref()?.get("model")?;
    image_input::model_input_has_image(model)
}

/// S2: whether the persisted pair declares image input in pi's own catalogue.
/// `None` when the catalogue does not describe that model at all, which is not
/// evidence of anything; the caller refuses instead of guessing.
pub(super) fn catalogue_model_accepts_images(
    paths: &ImageCapabilityPaths<'_>,
    provider: &str,
    model_id: &str,
) -> Option<bool> {
    if provider.trim().is_empty() || model_id.trim().is_empty() {
        return None;
    }
    let providers = crate::providers::read_provider_models_with_catalog(
        paths.models,
        paths.catalog,
        paths.credentials,
    )
    .ok()?;
    let provider_entry = providers.iter().find(|entry| entry.provider == provider)?;
    let model = provider_entry
        .models
        .iter()
        .find(|entry| entry.id == model_id)?;
    Some(
        model
            .modalities
            .iter()
            .any(|modality| modality.eq_ignore_ascii_case("image")),
    )
}

/// The title of a session opened by an image-only turn: there is no text to
/// derive one from, and an empty drawer row would say nothing at all.
fn image_only_title(count: usize) -> String {
    match count {
        1 => "Image".to_string(),
        other => format!("{other} images"),
    }
}

/// Both routes use the same validated row, model and image bounds. Resolve them
/// once before starting a process, not again when dispatching the core prompt.
pub(super) fn prepare_prompt(
    store: &Store,
    paths: &ImageCapabilityPaths<'_>,
    workspace_id: i64,
    session_id: i64,
    text: &str,
    images: &[PromptImage],
) -> Result<(SessionRow, SessionModelPair, Vec<PromptImage>), String> {
    let images = image_input::validate_prompt_images(images).map_err(display_err)?;
    // S2: a turn needs something to say, and images are something. An image-only
    // prompt is allowed ("image-only"); an empty turn is still refused.
    if text.trim().is_empty() && images.is_empty() {
        return Err("prompt text is empty".to_string());
    }
    let row = ensure_session_in_workspace(store, workspace_id, session_id)?;
    let pair = resolve_session_model_pair(store, paths.config_dir, &row)?;
    Ok((row, pair, images))
}

pub(super) struct CoreTurn<'a> {
    pub(super) text: String,
    pub(super) images: Vec<PromptImage>,
    pub(super) recall: Option<(&'a Path, &'a crate::memory::MemoryStore)>,
}

pub(super) fn send_core_prompt(
    store: &Store,
    paths: &ImageCapabilityPaths<'_>,
    runtime: &ProcessManager,
    row: &SessionRow,
    pair: &SessionModelPair,
    turn: CoreTurn<'_>,
) -> Result<(), String> {
    let CoreTurn {
        text,
        images,
        recall,
    } = turn;
    let session_id = row.id;
    if !images.is_empty() {
        let supported = match live_model_accepts_images(runtime, &session_id.to_string()) {
            Some(supported) => supported,
            None => catalogue_model_accepts_images(paths, &pair.provider, &pair.model)
                .ok_or_else(|| {
                    format!(
                        "cannot confirm that model {}/{} accepts image input; pick a model that does",
                        pair.provider, pair.model
                    )
                })?,
        };
        if !supported {
            return Err(format!(
                "model {}/{} does not accept image input; switch models to send images",
                pair.provider, pair.model
            ));
        }
    }

    // The first prompt names the session: the drawer shows this alias instead of
    // a generic label, and the row keeps `title = None` until then. The write
    // failure is deliberately ignored: it must never block the prompt.
    if row.title.is_none() {
        let title = derive_session_title(&text);
        let title = if title.is_empty() && !images.is_empty() {
            image_only_title(images.len())
        } else {
            title
        };
        let _ = store.set_session_title(session_id, &title);
    }

    let options = (!text.trim_start().starts_with('/'))
        .then(|| settings::load(&settings_file(paths.config_dir)).ok())
        .flatten();
    if options.as_ref().is_some_and(|s| s.preventive_compaction) {
        context::preflight(runtime, &session_id.to_string())?;
    }
    // Only after preflight: no memory projection during a potentially long
    // preventive compaction. Failure to find a relevant hint is a no-op.
    let lease = recall
        .filter(|_| options.is_some_and(|s| s.recall_workspace_memory))
        .and_then(|(data, memory)| {
            let workspace = workspace_by_id(store, row.workspace_id).ok()?;
            super::recall::prepare(data, memory, &row.pi_session_path, &workspace.path, &text)
        });
    let mut fields = serde_json::Map::new();
    fields.insert("message".to_string(), serde_json::Value::String(text));
    // The `images` key is absent for a text-only prompt, so that line is byte for
    // byte the one this path sent before images existed.
    if !images.is_empty() {
        fields.insert(
            "images".to_string(),
            serde_json::Value::Array(image_input::wire_images(&images)),
        );
    }
    let response = runtime
        .send(&session_id.to_string(), "prompt", fields)
        .map_err(display_err)?;
    drop(lease);
    if response.success {
        // A sent prompt is activity: the drawer sorts by `updated_at`, so the
        // session in use must climb to the top instead of sinking by creation.
        let _ = store.touch_session(session_id);
        Ok(())
    } else {
        Err(response
            .error
            .unwrap_or_else(|| "pi refused the prompt".to_string()))
    }
}

/// Alias for a session, derived from its first prompt: the first line with
/// whitespace collapsed, truncated on a word boundary. Deterministic and free,
/// unlike a model-written summary; a session can later be renamed by hand.
fn derive_session_title(text: &str) -> String {
    const MAX_CHARS: usize = 60;
    let first_line = text.lines().next().unwrap_or("").trim();
    let collapsed = first_line.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.chars().count() <= MAX_CHARS {
        return collapsed;
    }
    let mut kept = String::new();
    for word in collapsed.split(' ') {
        let candidate = if kept.is_empty() {
            word.to_string()
        } else {
            format!("{kept} {word}")
        };
        if candidate.chars().count() > MAX_CHARS - 1 {
            break;
        }
        kept = candidate;
    }
    if kept.is_empty() {
        return collapsed.chars().take(MAX_CHARS - 1).collect::<String>() + "…";
    }
    format!("{kept}…")
}

#[cfg(test)]
mod title_tests {
    use super::derive_session_title;

    #[test]
    fn short_prompts_become_the_title_verbatim() {
        assert_eq!(derive_session_title("Fix the drawer"), "Fix the drawer");
    }

    #[test]
    fn only_the_first_line_counts_and_whitespace_collapses() {
        assert_eq!(
            derive_session_title("  Add   session\n\nsecond line ignored  "),
            "Add session"
        );
    }

    #[test]
    fn long_prompts_are_cut_on_a_word_boundary_with_an_ellipsis() {
        let long = "Please refactor the session lifecycle so switching does not stop any process";
        let title = derive_session_title(long);
        assert!(title.ends_with('…'), "title was {title}");
        assert!(title.chars().count() <= 60, "title was {title}");
        // The cut lands between words, never mid-word.
        let body = title.trim_end_matches('…');
        assert!(long.starts_with(body), "title was {title}");
        assert!(!body.ends_with(' '));
    }

    #[test]
    fn a_single_giant_word_is_hard_cut() {
        let title = derive_session_title(&"x".repeat(120));
        assert_eq!(title.chars().count(), 60);
        assert!(title.ends_with('…'));
    }

    #[test]
    fn empty_prompt_yields_an_empty_title() {
        assert_eq!(derive_session_title("   \n  "), "");
    }
}
