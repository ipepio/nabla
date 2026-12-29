use super::*;
use crate::agents::{AgentProfile, save};

fn patch(name: &str) -> ProfileOverride {
    ProfileOverride {
        name: name.into(),
        disabled: false,
        model: Some("p/child/version".into()),
        effort: Some("high".into()),
    }
}

#[test]
fn cannot_add_tools_reenable_profiles_or_escape_the_master_switch() {
    let mut global = AgentsConfig {
        enabled: true,
        model_default: Some("p/fallback".into()),
        profiles: vec![
            AgentProfile {
                name: "Worker".into(),
                enabled: true,
                tools: vec!["read".into()],
                ..Default::default()
            },
            AgentProfile {
                name: "off".into(),
                ..Default::default()
            },
        ],
    };
    let delta = Overrides {
        disabled: false,
        profiles: vec![patch(" WORKER "), patch("off"), patch("new")],
    };
    let applied = delta.apply(global.clone());
    let active = applied.enabled_profiles().collect::<Vec<_>>();
    assert_eq!(active.len(), 1);
    assert_eq!(active[0].model.as_deref(), Some("p/child/version"));
    assert_eq!(active[0].effort.as_deref(), Some("high"));
    assert_eq!(active[0].tools, ["read"]);
    global.enabled = false;
    assert!(!delta.apply(global).delegation_active());
    assert!(serde_json::from_str::<Overrides>(r#"{"disabled":false,"profiles":[{"name":"Worker","disabled":false,"model":null,"effort":null,"tools":["bash"]}]}"#).is_err());
}

#[test]
fn all_defaults_can_be_disabled_without_reintroducing_templates() {
    let global = AgentsConfig {
        enabled: true,
        ..Default::default()
    };
    let delta = Overrides {
        disabled: false,
        profiles: global
            .enabled_profiles()
            .map(|p| ProfileOverride {
                disabled: true,
                ..patch(&p.name)
            })
            .collect(),
    };
    assert_eq!(delta.profiles.len(), 5);
    assert!(!delta.apply(global).delegation_active());
}

#[test]
fn sparse_live_edits_survive_reopening_only_the_named_chat_and_reset_to_latest_defaults() {
    let root = std::env::temp_dir().join(format!("nabla-session-agents-{}", std::process::id()));
    let a = Path::new("/demo/1-123.jsonl");
    let b = Path::new("/demo/1-124.jsonl");
    let global = AgentsConfig {
        enabled: true,
        ..Default::default()
    };
    save(&config_path(&root), &global).unwrap();
    assert!(effective(&root, a).unwrap().delegation_active());
    let off = Overrides {
        disabled: true,
        ..Default::default()
    };
    write(&root, a, &off).unwrap();
    assert!(!effective(&root, a).unwrap().delegation_active());
    assert!(effective(&root, b).unwrap().delegation_active());
    let file = root.join("session-agents/1-123.jsonl.json");
    fs::write(&file, "{corrupt").unwrap();
    assert!(effective(&root, a).is_err());
    write(&root, a, &Overrides::default()).unwrap();
    assert!(!file.exists());
    assert_eq!(effective(&root, a).unwrap(), global);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn rejects_ambiguous_names_acp_and_bad_effort() {
    let mut delta = Overrides {
        disabled: false,
        profiles: vec![patch("agent"), patch("AGENT")],
    };
    assert!(delta.normalize().is_err());
    delta.profiles.pop();
    delta.profiles[0].model = Some("acp:demo/cli".into());
    assert!(delta.normalize().is_err());
    delta.profiles[0].model = None;
    delta.profiles[0].effort = Some("turbo".into());
    assert!(delta.normalize().is_err());
}
