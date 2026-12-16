use super::*;

// B1: the tool list a user can only trust if it is really in the extension.
#[test]
fn the_question_extension_registers_the_three_ask_tools() {
    for tool in ["ask_select", "ask_confirm", "ask_input"] {
        assert!(
            ASK_EXTENSION_SOURCE.contains(tool),
            "the extension must register `{tool}`"
        );
    }
    // S2: the tools are dialogs that defer to pi's UI sub-protocol, never a
    // paraphrase of it.
    for dialog in ["ctx.ui.select(", "ctx.ui.confirm(", "ctx.ui.input("] {
        assert!(
            ASK_EXTENSION_SOURCE.contains(dialog),
            "the extension must call `{dialog}`"
        );
    }
    // S4: no question carries a timeout, in code or as a field. The word in
    // prose is fine; the `timeout:` field is what pi would honour.
    assert!(
        !ASK_EXTENSION_SOURCE.contains("timeout:"),
        "a question must never carry a timeout (S4)"
    );
    // S2: there is no built-in ask extension, and the identity must never
    // claim otherwise (L3 of the task doc).
    assert!(!ASK_EXTENSION_SOURCE.contains("builtin:ask"));
}

// S5: the identity announces the capability, because a capability the prompt
// never mentions is half a feature (L8 of `webview-control.md`).
#[test]
fn the_identity_announces_the_ask_tools() {
    for tool in ["ask_select", "ask_confirm", "ask_input"] {
        assert!(
            NABLA_SYSTEM_PROMPT.contains(tool),
            "the identity must name `{tool}`"
        );
    }
}

// B1: the extension is embedded and written to the data dir at boot, so `-e`
// always points at a file that matches this binary.
#[test]
fn materialize_ask_extension_writes_the_embedded_source_idempotently() {
    let scratch = Scratch::new("ask_extension");
    let path = materialize_ask_extension(&scratch.dir).expect("materialize");
    assert_eq!(path, scratch.dir.join("extensions").join("nabla-ask.ts"));
    assert_eq!(
        std::fs::read_to_string(&path).expect("read back"),
        ASK_EXTENSION_SOURCE
    );
    // A second boot answers the same path and rewrites the same bytes.
    let again = materialize_ask_extension(&scratch.dir).expect("materialize again");
    assert_eq!(again, path);
    assert_eq!(
        std::fs::read_to_string(&path).expect("read back"),
        ASK_EXTENSION_SOURCE
    );
}

// M2: the gate is embedded next to the question extension, and a stale copy
// under the data dir is replaced (an app update must not keep an old gate).
#[test]
fn materialize_permissions_extension_writes_the_embedded_source_idempotently() {
    let scratch = Scratch::new("permissions_extension");
    let path = materialize_permissions_extension(&scratch.dir).expect("materialize");
    assert_eq!(
        path,
        scratch.dir.join("extensions").join("nabla-permissions.ts")
    );
    assert_eq!(
        std::fs::read_to_string(&path).expect("read back"),
        PERMISSIONS_EXTENSION_SOURCE
    );
    std::fs::write(&path, "// stale gate\n").expect("write stale copy");
    let again = materialize_permissions_extension(&scratch.dir).expect("rematerialize");
    assert_eq!(again, path);
    assert_eq!(
        std::fs::read_to_string(&path).expect("read back"),
        PERMISSIONS_EXTENSION_SOURCE,
        "a stale gate must be replaced by the embedded one"
    );
}

// M2: the gate is only a gate if it really reads the mode per call, asks
// before a command, and never degrades to `yolo` when it cannot read the
// projection (L4: the fail-safe direction is `write`).
#[test]
fn the_permissions_extension_reads_the_mode_on_every_tool_call() {
    for needle in [
        "pi.on(\"tool_call\"",
        "NABLA_DATA_DIR",
        "permissions.json",
        "ctx.hasUI",
        "ctx.ui.confirm(",
    ] {
        assert!(
            PERMISSIONS_EXTENSION_SOURCE.contains(needle),
            "the gate must contain `{needle}`"
        );
    }
    // The three modes and the four tools S3 names, spelled out.
    for word in ["\"read\"", "\"write\"", "\"yolo\""] {
        assert!(PERMISSIONS_EXTENSION_SOURCE.contains(word), "{word}");
    }
    for tool in ["bash", "powershell", "edit", "write"] {
        assert!(PERMISSIONS_EXTENSION_SOURCE.contains(tool), "{tool}");
    }
    // L4: a read failure answers `write`, never `yolo`.
    assert!(
        !PERMISSIONS_EXTENSION_SOURCE.contains("return \"yolo\""),
        "an unreadable projection must never fall back to yolo"
    );
    // The sibling-preflight effect is documented where it can be read.
    assert!(PERMISSIONS_EXTENSION_SOURCE.contains("preflight"));
}

// H2 of `subagent-helpers.md`: the five tools a session can only have if this
// extension is loaded, and the two facts the feature would be dishonest
// without — no recursion, and the permission gate applied to the child's
// allowlist (H1.1: the parent's `tool_call` hook never sees a child).
// S1 of `agent-profiles.md`: and the profiles are Nabla's file, never a
// markdown convention inside the project.
#[test]
fn the_subagents_extension_registers_the_five_tools() {
    let source = subagent_sources();
    for tool in [
        "run_agent",
        "run_agents",
        "agent_status",
        "agent_cancel",
        "agent_send_message",
    ] {
        assert!(
            source.contains(tool),
            "the extension must register `{tool}`"
        );
    }
    // H1.1: the gate is applied while the allowlist is built, reading the
    // same projection the gate itself reads on every tool call.
    assert!(source.contains("permissions.json"));
    assert!(source.contains("NABLA_DATA_DIR"));
    // H1.2/H1.3: the SDK is the runner, and the child's file is ours to place.
    for needle in ["createAgentSession", "SessionManager.open", "excludeTools"] {
        assert!(source.contains(needle), "the extension must use `{needle}`");
    }
    // H2: the host contract is the manifest, keyed by the parent's own path.
    assert!(source.contains("getSessionFile()"));
    assert!(source.contains("parentSessionPath"));
    assert!(source.contains("\"subagents\""));
    // S6: a child never asks the human anything, so the extension must not
    // reach for the ask dialogs the question bridge owns.
    assert!(!source.contains("ctx.ui.select("));
    assert!(!source.contains("ctx.ui.input("));
}

// S1 of `agent-profiles.md`: the defect this feature exists to fix. The
// extension read `<cwd>/<CONFIG_DIR_NAME>/agents`, i.e. `.pi/agents` inside
// the project, and parsed frontmatter from it. Profiles are Nabla's now: one
// JSON file under the data dir, and nothing else.
#[test]
fn the_subagents_extension_reads_nablas_profile_store_and_not_the_project() {
    let source = subagent_sources();
    for needle in ["agents.json", "loadProfiles", "raw.enabled === true"] {
        assert!(
            source.contains(needle),
            "the extension must read Nabla's store: `{needle}` is missing"
        );
    }
    // The read-from-the-project path and its parser are gone, not disabled.
    for gone in [
        "splitFrontmatter",
        "readdirSync",
        "fieldTools",
        "`${join(cwd, CONFIG_DIR_NAME, \"agents\")}",
    ] {
        assert!(
            !source.contains(gone),
            "`{gone}` belongs to the retired `.pi/agents` reader"
        );
    }
    // S3: with nothing enabled, the answer is honest and points at Settings.
    assert!(source.contains("Settings → Subagents"));
    // S6: the model resolution order, in the order the spec names.
    assert!(source.contains("definition.model || store.defaultModel"));
}

// The optional compaction model uses Pi's hook and native compaction, never a
// second summary prompt, and reads the projection the host writes.
#[test]
fn the_compaction_extension_uses_pis_native_hook_and_projection() {
    for needle in [
        "pi.on(\"session_before_compact\"",
        "import { compact",
        "NABLA_DATA_DIR",
        "compaction.json",
        "ctx.modelRegistry.getApiKeyAndHeaders",
        "event.signal.throwIfAborted()",
    ] {
        assert!(
            COMPACTION_EXTENSION_SOURCE.contains(needle),
            "the compaction extension must contain `{needle}`"
        );
    }
}

#[test]
fn materialize_compaction_extension_writes_the_embedded_source_idempotently() {
    let scratch = Scratch::new("compaction_extension");
    let path = materialize_compaction_extension(&scratch.dir).expect("materialize");
    assert!(scratch.dir.join("extensions/nabla-context.ts").is_file());
    assert_eq!(
        path,
        scratch.dir.join("extensions").join("nabla-compaction.ts")
    );
    assert_eq!(
        std::fs::read_to_string(&path).expect("read back"),
        COMPACTION_EXTENSION_SOURCE
    );
    std::fs::write(&path, "// stale compaction hook\n").expect("write stale copy");
    let again = materialize_compaction_extension(&scratch.dir).expect("rematerialize");
    assert_eq!(again, path);
    assert_eq!(
        std::fs::read_to_string(&path).expect("read back"),
        COMPACTION_EXTENSION_SOURCE,
        "a stale compaction extension must be replaced by the embedded one"
    );
}

fn subagent_sources() -> String {
    std::iter::once(SUBAGENTS_EXTENSION_SOURCE)
        .chain(SUBAGENT_MODULES.iter().map(|(_, source)| *source))
        .collect::<Vec<_>>()
        .join("\n")
}

// H2: the extension is embedded and written at boot, so `-e` always points at
// a file that matches this binary — same rule as the two extensions above.
#[test]
fn materialize_subagents_extension_writes_the_embedded_source_idempotently() {
    let scratch = Scratch::new("subagents_extension");
    let path = materialize_subagents_extension(&scratch.dir).expect("materialize");
    assert_eq!(
        path,
        scratch.dir.join("extensions").join("nabla-subagents.ts")
    );
    assert_eq!(
        std::fs::read_to_string(&path).expect("read back"),
        SUBAGENTS_EXTENSION_SOURCE
    );
    for (name, source) in SUBAGENT_MODULES {
        let module = scratch.dir.join("extensions").join(name);
        assert_eq!(std::fs::read_to_string(&module).unwrap(), *source);
        std::fs::write(module, "// stale module").unwrap();
    }
    std::fs::write(&path, "// stale helpers\n").expect("write stale copy");
    let again = materialize_subagents_extension(&scratch.dir).expect("rematerialize");
    assert_eq!(again, path);
    assert_eq!(
        std::fs::read_to_string(&path).expect("read back"),
        SUBAGENTS_EXTENSION_SOURCE,
        "a stale copy must be replaced by the embedded one"
    );
    for (name, source) in SUBAGENT_MODULES {
        let module = scratch.dir.join("extensions").join(name);
        assert_eq!(std::fs::read_to_string(module).unwrap(), *source);
    }
    // S1: the built-in templates land beside the extension, byte for byte the
    // asset the Rust mirror embeds — no second copy of the prose.
    let defaults = scratch.dir.join("extensions").join(AGENT_DEFAULTS_FILE);
    assert_eq!(
        std::fs::read_to_string(&defaults).expect("the defaults travel with the extension"),
        crate::agents::defaults_source(),
        "the extension reads the same bytes `agents.rs` embeds"
    );
}
