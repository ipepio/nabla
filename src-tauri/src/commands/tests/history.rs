use super::*;

// S3: the transcript is normalized from pi's own file. The known shapes are
// a text message (content as parts), a tool entry, and plenty of lines this
// parser must ignore instead of failing on.
#[test]
fn session_transcript_normalizes_known_lines_and_skips_garbage() {
    let fixture = SessionFixture::new("transcript_shapes");
    let raw = concat!(
        r#"{"type":"message","message":{"role":"user","content":[{"type":"text","text":"hola"}],"timestamp":"2026-11-14T10:00:00Z"}}"#,
        "\n",
        r#"{"type":"message","message":{"role":"assistant","content":[{"type":"text","text":"parte uno"},{"type":"text","text":"parte dos"}]}}"#,
        "\n",
        r#"{"type":"message","message":{"role":"user","content":"texto plano"}}"#,
        "\n",
        r#"{"type":"tool_result","toolName":"bash","content":[{"type":"text","text":"salida del tool"}]}"#,
        "\n",
        "this line is not json at all",
        "\n",
        r#"{"type":"message","message":{"role":"system","content":"ignored"}}"#,
        "\n",
        r#"{"type":"message","message":{"role":"assistant","content":[]}}"#,
        "\n",
        "",
    );
    let row = fixture.add_session("s1.jsonl", true, raw);

    let messages = session_transcript_for(&fixture.store, &row.id.to_string()).expect("transcript");
    assert_eq!(
        messages.len(),
        4,
        "garbage, unknown roles and empty text are skipped"
    );
    assert_eq!(messages[0].role, "user");
    assert_eq!(messages[0].text, "hola");
    assert_eq!(messages[0].at.as_deref(), Some("2026-11-14T10:00:00Z"));
    assert_eq!(messages[1].role, "assistant");
    assert_eq!(
        messages[1].text, "parte uno\nparte dos",
        "array content is the text of its parts"
    );
    assert_eq!(messages[1].at, None, "a line without a stamp has no `at`");
    assert_eq!(messages[2].role, "user");
    assert_eq!(
        messages[2].text, "texto plano",
        "string content is accepted"
    );
    assert_eq!(messages[3].role, "tool");
    assert_eq!(messages[3].text, "salida del tool");

    // The roles are a closed set, whatever the file says.
    for message in &messages {
        assert!(
            ["user", "assistant", "tool"].contains(&message.role.as_str()),
            "unexpected role: {}",
            message.role
        );
    }
}

// Issue #5: a user turn's images are part of the transcript, not just
// of the live bubble. pi stores them as its own ImageContent, and an
// image-only turn has no text at all; a malformed image is skipped, not
// rendered as a broken thumbnail.
#[test]
fn session_transcript_keeps_user_images_and_image_only_turns() {
    let fixture = SessionFixture::new("transcript_images");
    let raw = concat!(
        r#"{"type":"message","message":{"role":"user","content":[{"type":"text","text":"mira esto"},{"type":"image","data":"AAAA","mimeType":"image/png"},{"type":"image","data":"BBBB","mimeType":"image/jpg"}]}}"#,
        "\n",
        r#"{"type":"message","message":{"role":"user","content":[{"type":"image","data":"CCCC","mimeType":"image/webp"}]}}"#,
        "\n",
        r#"{"type":"message","message":{"role":"user","content":[{"type":"image","data":"DDDD","mimeType":"text/plain"}]}}"#,
        "\n",
        "",
    );
    let row = fixture.add_session("images.jsonl", true, raw);

    let messages = session_transcript_for(&fixture.store, &row.id.to_string()).expect("transcript");
    assert_eq!(messages.len(), 2, "the mime-less message is not a card");
    assert_eq!(messages[0].text, "mira esto");
    assert_eq!(
        messages[0].images,
        vec![
            PromptImage {
                mime_type: "image/png".to_string(),
                data: "AAAA".to_string(),
            },
            PromptImage {
                mime_type: "image/jpeg".to_string(),
                data: "BBBB".to_string(),
            },
        ],
        "jpg is normalized and the order is pi's"
    );
    assert_eq!(messages[1].text, "");
    assert_eq!(messages[1].images.len(), 1);
    assert_eq!(messages[1].images[0].mime_type, "image/webp");

    let json = serde_json::to_value(&messages[1]).expect("serialize");
    assert_eq!(json["images"][0]["mimeType"], "image/webp");
}

// Issue #5: the snapshot carries a marker for an image-bearing turn, never
// the image itself. A row written before the marker still parses, and the
// short-lived build that copied base64 into the row is ignored on read.
#[test]
fn session_preview_marks_image_turns_without_storing_the_payload() {
    let fixture = SessionFixture::new("preview_images");
    let row = fixture.add_session("preview-images.jsonl", true, "");
    let mut with_image = preview("user", "mira\nImágenes: 1", None, None);
    with_image.has_images = true;

    assert!(save_session_preview_for(
        &fixture.store,
        row.id,
        &[with_image.clone()]
    ));
    assert_eq!(
        load_session_preview_for(&fixture.store, row.id),
        Some(vec![with_image.clone()])
    );
    let stored = serde_json::to_value(&with_image).expect("serialize");
    assert_eq!(stored["hasImages"], serde_json::json!(true));
    assert!(
        stored.get("images").is_none(),
        "the preview never carries image bytes: {stored}"
    );

    // A marker on a non-user turn is not an attachment; only the user can
    // carry one.
    let mut assistant = preview("assistant", "listo", None, None);
    assistant.has_images = true;
    assert!(save_session_preview_for(
        &fixture.store,
        row.id,
        &[assistant]
    ));
    let loaded = load_session_preview_for(&fixture.store, row.id).expect("preview");
    assert!(!loaded[0].has_images, "only a user turn can bear images");

    // A row from an older build has no marker; `default` must make it
    // readable instead of throwing the preview away.
    let old = r#"[{"role":"user","text":"sin imagen","reasoning":null,"at":null}]"#;
    fixture
        .store
        .upsert_session_preview(row.id, old, &now_iso())
        .expect("store old preview");
    let loaded = load_session_preview_for(&fixture.store, row.id).expect("old preview parses");
    assert_eq!(loaded.len(), 1);
    assert!(!loaded[0].has_images);

    // And the image-carrying row a previous build stored is read as a plain
    // text turn: the unknown `images` field is ignored, not re-serialized.
    let legacy = r#"[{"role":"user","text":"mira","reasoning":null,"at":null,"images":[{"mimeType":"image/png","data":"AAAA"}]}]"#;
    fixture
        .store
        .upsert_session_preview(row.id, legacy, &now_iso())
        .expect("store legacy preview");
    let loaded = load_session_preview_for(&fixture.store, row.id).expect("legacy parses");
    assert_eq!(loaded.len(), 1);
    assert!(!loaded[0].has_images);
    let json = serde_json::to_value(&loaded[0]).expect("serialize legacy");
    assert!(json.get("images").is_none());
}

// S3: a session pi has not written yet opens with an empty transcript, and
// an unindexed id is still an error (never an empty silent success).
#[test]
fn session_transcript_is_empty_for_a_missing_file_and_errors_for_an_unknown_id() {
    let fixture = SessionFixture::new("transcript_missing");
    let row = fixture.add_session("never-written.jsonl", false, "");

    let messages = session_transcript_for(&fixture.store, &row.id.to_string())
        .expect("a missing session file is not an error");
    assert!(messages.is_empty(), "got {messages:?}");

    let err = session_transcript_for(&fixture.store, "919191")
        .expect_err("an unindexed id has no transcript");
    assert!(err.contains("unknown session"), "got {err:?}");
}

// S3: a long session is capped at the newest 400 messages, oldest first, so
// the bridge payload stays bounded and the UI still shows the recent tail.
#[test]
fn session_transcript_keeps_only_the_newest_four_hundred_messages() {
    let fixture = SessionFixture::new("transcript_cap");
    let mut raw = String::new();
    for index in 0..450 {
        raw.push_str(&format!(
            "{{\"type\":\"message\",\"message\":{{\"role\":\"user\",\"content\":\"m{index}\"}}}}\n"
        ));
    }
    let row = fixture.add_session("long.jsonl", true, &raw);

    let messages = session_transcript_for(&fixture.store, &row.id.to_string()).expect("transcript");
    assert_eq!(messages.len(), TRANSCRIPT_MESSAGE_LIMIT, "capped at 400");
    assert_eq!(
        messages.first().map(|message| message.text.as_str()),
        Some("m50"),
        "the oldest lines are dropped"
    );
    assert_eq!(
        messages.last().map(|message| message.text.as_str()),
        Some("m449"),
        "the newest message is kept"
    );
}

// Phase 3.4: streaming keeps the newest 400 messages from a long history,
// still parses a final record without a trailing newline, and preserves
// user images under the shared normalizer.
#[test]
fn session_transcript_streams_the_newest_messages_without_a_trailing_newline() {
    let fixture = SessionFixture::new("transcript_streaming");
    let mut raw = String::new();
    for index in 0..450 {
        if index > 0 {
            raw.push('\n');
        }
        if index == 449 {
            raw.push_str(&format!(
                r#"{{"type":"message","message":{{"role":"user","content":[{{"type":"text","text":"m{index}"}},{{"type":"image","data":" AAAA ","mimeType":"image/jpg"}}]}}}}"#
            ));
        } else {
            raw.push_str(&format!(
                "{{\"type\":\"message\",\"message\":{{\"role\":\"user\",\"content\":\"m{index}\"}}}}"
            ));
        }
    }
    let row = fixture.add_session("streamed.jsonl", true, &raw);

    let messages = session_transcript_for(&fixture.store, &row.id.to_string()).expect("transcript");
    assert_eq!(messages.len(), TRANSCRIPT_MESSAGE_LIMIT);
    assert_eq!(
        messages.first().map(|message| message.text.as_str()),
        Some("m50"),
        "older records are dropped while streaming"
    );
    let last = messages.last().expect("newest message is kept");
    assert_eq!(last.text, "m449");
    assert_eq!(
        last.images,
        vec![PromptImage {
            mime_type: "image/jpeg".to_string(),
            data: "AAAA".to_string(),
        }],
        "the no-trailing-newline final record still normalizes its image"
    );
}

// The streamed line normalizer keeps the old semantics: surrounding
// whitespace and CRLF are tolerated, blank and malformed lines are skipped,
// and a zero limit keeps nothing.
#[test]
fn transcript_message_normalization_keeps_trimmed_lines_and_drops_garbage() {
    let raw = " \r\n {\"type\":\"message\",\"message\":{\"role\":\"user\",\"content\":\"hola\"}} \r\nnot json\n{\"type\":\"message_delta\"}\n{\"type\":\"message\",\"message\":{\"role\":\"assistant\",\"content\":[]}}";
    let messages = transcript_messages(raw, TRANSCRIPT_MESSAGE_LIMIT);
    assert_eq!(messages.len(), 1, "got {messages:?}");
    assert_eq!(messages[0].role, "user");
    assert_eq!(messages[0].text, "hola");
    assert!(transcript_messages(raw, 0).is_empty());
}

// Phase 3.4: images are validated before their payload is copied, and the
// first four valid images win while malformed and excess blocks are skipped.
#[test]
fn bounded_user_images_skips_invalid_and_excess_blocks() {
    let content = serde_json::json!([
        {"type": "image", "data": "not base64!", "mimeType": "image/png"},
        {"type": "image", "data": " AAAA ", "mimeType": "image/jpg"},
        {"type": "text", "text": "ignored"},
        {"type": "image", "data": "BBBB", "mimeType": "text/plain"},
        {"type": "image", "data": "CCCC", "mimeType": "image/png"},
        {"type": "image", "data": "DDDD", "mimeType": "image/gif"},
        {"type": "image", "data": "EEEE", "mimeType": "image/webp"},
        {"type": "image", "data": "FFFF", "mimeType": "image/png"}
    ]);
    let images = bounded_user_images(Some(&content));
    assert_eq!(
        images,
        vec![
            PromptImage {
                mime_type: "image/jpeg".to_string(),
                data: "AAAA".to_string(),
            },
            PromptImage {
                mime_type: "image/png".to_string(),
                data: "CCCC".to_string(),
            },
            PromptImage {
                mime_type: "image/gif".to_string(),
                data: "DDDD".to_string(),
            },
            PromptImage {
                mime_type: "image/webp".to_string(),
                data: "EEEE".to_string(),
            },
        ]
    );
    assert!(bounded_user_images(None).is_empty());

    let list = vec![
        PromptImage {
            mime_type: "image/png".to_string(),
            data: "AAAA".to_string(),
        },
        PromptImage {
            mime_type: "text/plain".to_string(),
            data: "BBBB".to_string(),
        },
        PromptImage {
            mime_type: "image/png".to_string(),
            data: "CCCC".to_string(),
        },
        PromptImage {
            mime_type: "image/gif".to_string(),
            data: "DDDD".to_string(),
        },
        PromptImage {
            mime_type: "image/webp".to_string(),
            data: "EEEE".to_string(),
        },
        PromptImage {
            mime_type: "image/png".to_string(),
            data: "FFFF".to_string(),
        },
    ];
    assert_eq!(
        bounded_image_list(&list).len(),
        image_input::MAX_PROMPT_IMAGES
    );
    assert!(bounded_image_list(&[]).is_empty());
}

// A file that is not valid UTF-8 is still reported as a read error, exactly
// like the old whole-file read did, never silently truncated.
#[test]
fn session_transcript_reports_an_invalid_utf8_file_as_a_read_error() {
    let fixture = SessionFixture::new("transcript_bad_utf8");
    let row = fixture.add_session("bad.jsonl", false, "");
    std::fs::write(
        fixture.path("bad.jsonl"),
        b"{\"type\":\"message\",\"message\":{\"role\":\"user\",\"content\":\"ok\"}}\n{\"type\":\"message\",\"message\":{\"role\":\"user\",\"content\":\"\xff\"}}\n",
    )
    .expect("write invalid UTF-8 transcript");

    let err = session_transcript_for(&fixture.store, &row.id.to_string())
        .expect_err("invalid UTF-8 is a read error");
    assert!(err.contains("cannot read pi session file"), "got {err:?}");
    assert!(err.contains("UTF-8"), "got {err:?}");
}

// S3 contract shape: `{ role, text, at }`, `at` is null when the file line
// carried no stamp. The TS contract mirrors these keys exactly.
#[test]
fn transcript_message_serializes_as_role_text_and_at() {
    let json = serde_json::to_value(TranscriptMessage {
        role: "user".to_string(),
        text: "hola".to_string(),
        at: None,
        images: Vec::new(),
        usage: None,
    })
    .expect("serialize");
    assert_eq!(json["role"], serde_json::json!("user"));
    assert_eq!(json["text"], serde_json::json!("hola"));
    assert_eq!(json["at"], serde_json::Value::Null);
    assert!(
        json.get("images").is_none(),
        "a text-only message adds no images key: {json}"
    );
}

// ── session preview (instant first paint) ───────────────────────────────

fn preview(role: &str, text: &str, reasoning: Option<&str>, at: Option<&str>) -> PreviewMessage {
    PreviewMessage {
        role: role.to_string(),
        text: text.to_string(),
        reasoning: reasoning.map(str::to_string),
        at: at.map(str::to_string),
        has_images: false,
    }
}

// The whole point of the preview: the newest turns come back exactly as they
// went in, reasoning included — the part pi's JSONL file never stored.
#[test]
fn session_preview_round_trips_with_its_reasoning() {
    let fixture = SessionFixture::new("preview_round_trip");
    let row = fixture.add_session("preview.jsonl", true, "");
    let messages = vec![
        preview(
            "user",
            "¿cómo va el chat?",
            None,
            Some("2026-05-01T10:00:00Z"),
        ),
        preview(
            "assistant",
            "Pinta desde el preview.",
            Some("El usuario quiere que abra rápido."),
            Some("2026-05-01T10:00:02Z"),
        ),
        preview("tool", "read src/App.vue", None, None),
    ];

    assert!(
        save_session_preview_for(&fixture.store, row.id, &messages),
        "an indexed session stores its preview"
    );
    assert_eq!(
        load_session_preview_for(&fixture.store, row.id),
        Some(messages),
        "the preview reads back message by message, reasoning included"
    );

    // A later snapshot of the same session replaces the previous one.
    let shorter = vec![preview("user", "solo esto", None, None)];
    assert!(save_session_preview_for(&fixture.store, row.id, &shorter));
    assert_eq!(
        load_session_preview_for(&fixture.store, row.id),
        Some(shorter)
    );
}

// A snapshot written before pi's file grew is no longer worth painting: the
// file has turns the preview does not, so the caller reads the file instead.
#[test]
fn session_preview_is_dropped_once_pis_file_outgrows_it() {
    let fixture = SessionFixture::new("preview_stale");
    let row = fixture.add_session("stale.jsonl", true, "");
    // Written by hand with a stamp the file's own mtime is well past.
    assert!(
        fixture
            .store
            .upsert_session_preview(row.id, "[]", "2020-01-01T00:00:00Z")
            .expect("store a stale preview")
    );
    assert_eq!(
        load_session_preview_for(&fixture.store, row.id),
        None,
        "a preview pi's file outgrew is not painted"
    );
}

// A corrupt snapshot is not an error: the caller falls back to pi's file, so a
// preview written by an older build can never keep a session from opening.
#[test]
fn session_preview_answers_none_when_the_stored_json_is_corrupt() {
    let fixture = SessionFixture::new("preview_corrupt");
    let row = fixture.add_session("corrupt.jsonl", true, "");
    assert!(
        fixture
            .store
            .upsert_session_preview(row.id, "{not json at all", &now_iso())
            .expect("store the corrupt preview")
    );
    assert_eq!(load_session_preview_for(&fixture.store, row.id), None);
}

// Saving is best-effort: an id that is not indexed stores nothing and says so
// instead of failing the turn that produced the snapshot.
#[test]
fn saving_a_preview_for_an_unindexed_session_writes_nothing() {
    let fixture = SessionFixture::new("preview_unindexed");
    assert!(!save_session_preview_for(
        &fixture.store,
        9_999,
        &[preview("user", "hola", None, None)]
    ));
    assert_eq!(load_session_preview_for(&fixture.store, 9_999), None);
}

// The preview is bounded: a long conversation keeps its newest messages, which
// are the ones an open is looking at, and unknown roles are dropped instead of
// costing a paint the UI cannot render.
#[test]
fn session_preview_keeps_the_newest_messages_and_only_renderable_roles() {
    let fixture = SessionFixture::new("preview_cap");
    let row = fixture.add_session("cap.jsonl", true, "");
    let mut messages: Vec<PreviewMessage> = (0..PREVIEW_MESSAGE_LIMIT + 5)
        .map(|index| preview("user", &format!("m{index}"), None, None))
        .collect();
    messages.push(preview("system", "no se renderiza", None, None));

    assert!(save_session_preview_for(&fixture.store, row.id, &messages));
    let stored = load_session_preview_for(&fixture.store, row.id).expect("preview");
    assert_eq!(stored.len(), PREVIEW_MESSAGE_LIMIT, "capped");
    assert_eq!(stored.first().map(|m| m.text.as_str()), Some("m5"));
    assert_eq!(
        stored.last().map(|m| m.text.as_str()),
        Some(format!("m{}", PREVIEW_MESSAGE_LIMIT + 4).as_str()),
        "a role the transcript does not render is not stored"
    );
}

// Contract shape: `{ role, text, reasoning, at }`, `null` for what was never
// there. The TS mirror (`PreviewMessage` in `src/contracts/types.ts`) is these
// exact keys.
#[test]
fn preview_message_serializes_as_role_text_reasoning_and_at() {
    let json = serde_json::to_value(preview("assistant", "hola", None, None)).expect("serialize");
    assert_eq!(json["role"], serde_json::json!("assistant"));
    assert_eq!(json["text"], serde_json::json!("hola"));
    assert_eq!(json["reasoning"], serde_json::Value::Null);
    assert_eq!(json["at"], serde_json::Value::Null);
    assert!(
        json.get("images").is_none(),
        "a snapshot without attachments adds no images key: {json}"
    );
    assert!(
        json.get("hasImages").is_none(),
        "a text-only turn omits the marker: {json}"
    );
    // And the null fields parse back as absent options, so a payload with no
    // reasoning is not a decode error.
    let parsed: PreviewMessage = serde_json::from_value(json).expect("deserialize");
    assert_eq!(parsed.reasoning, None);
    assert!(!parsed.has_images);
}
