//! Translate declared OpenAI-compatible capabilities into Pi configuration.
//! No inference from provider or model names. Only Pi decides the live menu.
use crate::settings::THINKING_LEVELS;
use serde_json::{Map, Value};

pub(super) fn discover(entry: &Value) -> (Option<bool>, Vec<String>) {
    let declared = entry["supports_reasoning"]
        .as_bool()
        .or_else(|| entry["reasoning"].as_bool())
        .or_else(|| entry["capabilities"]["reasoning"].as_bool());
    if declared == Some(false) {
        return (Some(false), Vec::new());
    }
    let mut levels = Vec::new();
    if let Some(values) = entry["reasoning_effort_levels"].as_array() {
        for level in values.iter().filter_map(Value::as_str) {
            if (level == "none" || THINKING_LEVELS[1..].contains(&level))
                && !levels.iter().any(|known| known == level)
            {
                levels.push(level.to_owned());
            }
        }
    }
    let supported = entry["supported_parameters"]
        .as_array()
        .is_some_and(|params| {
            params
                .iter()
                .any(|p| matches!(p.as_str(), Some("reasoning" | "reasoning_effort")))
        });
    let reasoning =
        declared.or_else(|| (supported || levels.iter().any(|s| s != "none")).then_some(true));
    (reasoning, levels)
}

/// Absence is not a request to disable reasoning. An existing map can contain
/// provider-specific aliases and always wins over a discovered ladder.
pub(super) fn apply(model: &mut Map<String, Value>, reasoning: Option<bool>, levels: &[String]) {
    let Some(enabled) = reasoning else { return };
    model.insert("reasoning".into(), Value::Bool(enabled));
    if !enabled || levels.is_empty() || model.contains_key("thinkingLevelMap") {
        return;
    }
    let mut map = Map::new();
    for &level in THINKING_LEVELS {
        let wire = if level == "off" { "none" } else { level };
        let value = if levels.iter().any(|s| s == wire) {
            Value::String(wire.into())
        } else {
            Value::Null
        };
        map.insert(level.into(), value);
    }
    // Never leave Pi with an empty list, even for an invalid IPC payload.
    if map.values().any(Value::is_string) {
        model.insert("thinkingLevelMap".into(), Value::Object(map));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn nan_effort_levels_are_allowlisted_and_map_none_to_pi_off() {
        let (flag, levels) = discover(&json!({
            "supports_reasoning": true,
            "reasoning_effort_levels": ["none", "low", "high", "xhigh", "max", "max", "other", 8]
        }));
        assert_eq!(levels, ["none", "low", "high", "xhigh", "max"]);
        let mut model = Map::new();
        apply(&mut model, flag, &levels);
        assert_eq!(
            model["thinkingLevelMap"],
            json!({
                "off":"none", "minimal":null, "low":"low", "medium":null,
                "high":"high", "xhigh":"xhigh", "max":"max"
            })
        );
        apply(&mut model, Some(false), &[]);
        apply(&mut model, Some(true), &["minimal".into()]);
        assert_eq!(model["thinkingLevelMap"]["max"], "max");
    }

    #[test]
    fn explicit_false_wins_and_unknown_metadata_is_not_a_positive_signal() {
        assert_eq!(
            discover(&json!({"supports_reasoning":false,"reasoning_effort_levels":["high"]})),
            (Some(false), vec![])
        );
        assert_eq!(
            discover(&json!({"reasoning":"false","reasoning_effort_levels":["unknown"]})),
            (None, vec![])
        );
        assert_eq!(
            discover(&json!({"reasoning_effort_levels":["low"]})).0,
            Some(true)
        );
    }
}
