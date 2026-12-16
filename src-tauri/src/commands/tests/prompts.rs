use super::*;

// ── S1-S2 of `composer-image-input.md`: prompts that carry images ─────────

/// Exercise both prompt preparation and core dispatch without a Tauri state.
fn send_prompt_for(
    store: &Store,
    paths: &ImageCapabilityPaths<'_>,
    runtime: &ProcessManager,
    workspace_id: i64,
    session_id: i64,
    text: String,
    images: Vec<PromptImage>,
) -> Result<(), String> {
    let (row, pair, images) =
        prepare_prompt(store, paths, workspace_id, session_id, &text, &images)?;
    let turn = CoreTurn {
        text,
        images,
        recall: None,
    };
    send_core_prompt(store, paths, runtime, &row, &pair, turn)
}

/// The paths the image preflight reads, rooted in the fixture's own home.
pub(super) fn image_paths(
    fixture: &SessionFixture,
) -> (
    std::path::PathBuf,
    std::path::PathBuf,
    std::path::PathBuf,
    std::path::PathBuf,
) {
    let home = fixture.path("home");
    (
        fixture.config_dir(),
        models_file(&home),
        catalog_file(&home),
        credentials_file(&home),
    )
}

/// S2: the image-only turn reaches the child as pi's own `ImageContent`, and
/// the session it opens is titled from what it carried (there is no text to
/// derive a title from).
#[cfg(unix)]
#[test]
fn send_prompt_carries_the_images_pi_expects() {
    let fixture = SessionFixture::new("prompt_images");
    let script = fixture.write_image_pi("fake-pi.sh", r#"["text","image"]"#);
    fixture.write_settings(&script);
    let row = fixture.add_session("s1.jsonl", true, "");
    let runtime = lifecycle_runtime();
    let key = row.id.to_string();
    block_on(open_session_core(
        &fixture.store,
        &runtime,
        &fixture.config_dir(),
        &registered_gate(),
        &key,
    ))
    .expect("open session");

    let (config_dir, models, catalog, credentials) = image_paths(&fixture);
    let paths = ImageCapabilityPaths {
        config_dir: &config_dir,
        models: &models,
        catalog: &catalog,
        credentials: &credentials,
    };
    send_prompt_for(
        &fixture.store,
        &paths,
        &runtime,
        fixture.workspace_id,
        row.id,
        String::new(),
        vec![PromptImage {
            mime_type: "image/jpg".to_string(),
            data: "Zm9v".to_string(),
        }],
    )
    .expect("send the image-only prompt");

    let sent = recorded_stdin(&fixture, "fake-pi.sh");
    let request = sent
        .iter()
        .map(|line| serde_json::from_str::<serde_json::Value>(line).expect("json line"))
        .find(|value| value["type"] == "prompt")
        .expect("the child must receive the prompt");
    assert_eq!(request["message"], "", "an image-only turn has no text");
    assert_eq!(
        request["images"],
        serde_json::json!([{"type": "image", "data": "Zm9v", "mimeType": "image/jpeg"}]),
        "got: {request}"
    );
    assert_eq!(
        fixture
            .store
            .session_by_id(row.id)
            .expect("session row")
            .expect("row")
            .title
            .as_deref(),
        Some("Image"),
        "an image-only first prompt still names the session"
    );

    runtime.stop_all();
}

// S1-S2: a text-only prompt is the same protocol line this path sent before
// images existed — no empty `images` key, so nothing about it changed.
#[cfg(unix)]
#[test]
fn send_prompt_keeps_the_text_only_wire_line_unchanged() {
    let fixture = SessionFixture::new("prompt_text_only");
    let script = fixture.write_image_pi("fake-pi.sh", r#"["text","image"]"#);
    fixture.write_settings(&script);
    let row = fixture.add_session("s1.jsonl", true, "");
    let runtime = lifecycle_runtime();
    let key = row.id.to_string();
    block_on(open_session_core(
        &fixture.store,
        &runtime,
        &fixture.config_dir(),
        &registered_gate(),
        &key,
    ))
    .expect("open session");

    let (config_dir, models, catalog, credentials) = image_paths(&fixture);
    let paths = ImageCapabilityPaths {
        config_dir: &config_dir,
        models: &models,
        catalog: &catalog,
        credentials: &credentials,
    };
    send_prompt_for(
        &fixture.store,
        &paths,
        &runtime,
        fixture.workspace_id,
        row.id,
        "Fix the drawer".to_string(),
        Vec::new(),
    )
    .expect("send the text prompt");

    let sent = recorded_stdin(&fixture, "fake-pi.sh");
    let request = sent
        .iter()
        .map(|line| serde_json::from_str::<serde_json::Value>(line).expect("json line"))
        .find(|value| value["type"] == "prompt")
        .expect("the child must receive the prompt");
    assert_eq!(request["message"], "Fix the drawer");
    assert!(
        request.get("images").is_none(),
        "a text-only prompt carries no images key: {request}"
    );

    runtime.stop_all();
}

// S2: the live model is asked, and a model that declares text only is a
// refusal *before* the prompt leaves — no silent model switch, no dropped
// image. The session keeps its untitled row: nothing was sent.
#[cfg(unix)]
#[test]
fn send_prompt_refuses_images_for_a_text_only_model() {
    let fixture = SessionFixture::new("prompt_images_refused");
    let script = fixture.write_image_pi("fake-pi.sh", r#"["text"]"#);
    fixture.write_settings(&script);
    let row = fixture.add_session("s1.jsonl", true, "");
    let runtime = lifecycle_runtime();
    let key = row.id.to_string();
    block_on(open_session_core(
        &fixture.store,
        &runtime,
        &fixture.config_dir(),
        &registered_gate(),
        &key,
    ))
    .expect("open session");

    let (config_dir, models, catalog, credentials) = image_paths(&fixture);
    let paths = ImageCapabilityPaths {
        config_dir: &config_dir,
        models: &models,
        catalog: &catalog,
        credentials: &credentials,
    };
    let err = send_prompt_for(
        &fixture.store,
        &paths,
        &runtime,
        fixture.workspace_id,
        row.id,
        "look".to_string(),
        vec![PromptImage {
            mime_type: "image/png".to_string(),
            data: "Zm9v".to_string(),
        }],
    )
    .expect_err("a text-only model refuses the image");
    assert!(
        err.contains("does not accept image input"),
        "the refusal explains the capability, not a protocol error: {err}"
    );

    let sent = recorded_stdin(&fixture, "fake-pi.sh");
    assert!(
        !sent.iter().any(|line| line.contains("\"type\":\"prompt\"")),
        "nothing reached the child as a prompt: {sent:?}"
    );
    assert_eq!(
        fixture
            .store
            .session_by_id(row.id)
            .expect("session row")
            .expect("row")
            .title,
        None,
        "a refused prompt does not title the session"
    );

    runtime.stop_all();
}

// S2: the bounds are validated before anything is sent or titled, and each
// rejection names its own reason. No session is needed: the validation comes
// first, which is what keeps a bad payload away from the child.
#[test]
fn send_prompt_rejects_an_empty_turn_and_malformed_images() {
    let fixture = SessionFixture::new("prompt_images_bounds");
    let (config_dir, models, catalog, credentials) = image_paths(&fixture);
    let paths = ImageCapabilityPaths {
        config_dir: &config_dir,
        models: &models,
        catalog: &catalog,
        credentials: &credentials,
    };
    let runtime = lifecycle_runtime();
    let key = "999";

    let empty = send_prompt_for(
        &fixture.store,
        &paths,
        &runtime,
        fixture.workspace_id,
        key.parse().expect("id"),
        "   ".to_string(),
        Vec::new(),
    )
    .expect_err("an empty turn is refused");
    assert_eq!(empty, "prompt text is empty");

    let too_many = vec![
        PromptImage {
            mime_type: "image/png".to_string(),
            data: "Zm9v".to_string(),
        };
        image_input::MAX_PROMPT_IMAGES + 1
    ];
    let err = send_prompt_for(
        &fixture.store,
        &paths,
        &runtime,
        fixture.workspace_id,
        key.parse().expect("id"),
        "look".to_string(),
        too_many,
    )
    .expect_err("too many images are refused");
    assert!(err.contains("at most 4 images"), "{err}");

    for (mime, data, expected) in [
        ("text/plain", "Zm9v", "unsupported image format"),
        ("image/png", "not base64!", "invalid image data"),
        ("image/png", "", "invalid image data"),
    ] {
        let err = send_prompt_for(
            &fixture.store,
            &paths,
            &runtime,
            fixture.workspace_id,
            key.parse().expect("id"),
            "look".to_string(),
            vec![PromptImage {
                mime_type: mime.to_string(),
                data: data.to_string(),
            }],
        )
        .expect_err("a malformed image is refused");
        assert!(err.contains(expected), "{mime:?}/{data:?}: {err}");
    }
}

// S2: with no live child (or a pi that does not report its model), the answer
// comes from pi's own catalogue. A model the catalogue does not describe is
// not guessed: the caller refuses instead.
#[test]
fn image_capability_falls_back_to_pis_catalogue() {
    let fixture = SessionFixture::new("image_catalogue");
    let (config_dir, models, catalog, credentials) = image_paths(&fixture);
    std::fs::create_dir_all(models.parent().expect("models parent")).expect("create pi agent dir");
    std::fs::write(
        &models,
        r#"{"providers":{"nan":{"name":"NaN","baseUrl":"https://nan.test/v1","apiKey":"sk-nan","models":[{"id":"vision","name":"Vision","input":["text","image"]},{"id":"plain","name":"Plain","input":["text"]}]}}}"#,
    )
    .expect("write models.json");
    settings::save(
        &settings_file(&config_dir),
        &Settings {
            provider: "nan".to_string(),
            model: "vision".to_string(),
            ..Settings::default()
        },
    )
    .expect("save settings");
    let paths = ImageCapabilityPaths {
        config_dir: &config_dir,
        models: &models,
        catalog: &catalog,
        credentials: &credentials,
    };

    assert_eq!(
        catalogue_model_accepts_images(&paths, "nan", "vision"),
        Some(true)
    );
    assert_eq!(
        catalogue_model_accepts_images(&paths, "nan", "plain"),
        Some(false)
    );
    assert_eq!(
        catalogue_model_accepts_images(&paths, "nan", "missing"),
        None,
        "a model the catalogue does not describe is not guessed"
    );
    assert_eq!(catalogue_model_accepts_images(&paths, "", "vision"), None);
}
