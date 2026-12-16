//! Only our small status envelope is forwarded. Ordinary Pi notifications,
//! credentials, provider errors and the actual checkpoint never cross this path.
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CompactionStatus {
    phase: String,
    reason: String,
    model: Option<String>,
    fallback: bool,
    chars: Option<u64>,
    duration_ms: u64,
}

pub(super) fn project(frame: &Value) -> Option<CompactionStatus> {
    if frame["method"] != "setStatus" || frame["statusKey"] != "nabla.compaction" {
        return None;
    }
    let raw = frame["statusText"].as_str()?;
    if raw.len() > 1024 {
        return None;
    }
    let mut report: CompactionStatus = serde_json::from_str(raw).ok()?;
    if !matches!(
        report.phase.as_str(),
        "running" | "complete" | "aborted" | "failed"
    ) || !matches!(report.reason.as_str(), "manual" | "threshold" | "overflow")
    {
        return None;
    }
    report.model = report.model.filter(|model| {
        model.len() <= 240
            && model.contains('/')
            && model
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_./:@+".contains(&b))
    });
    Some(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn status_is_bounded_and_only_for_our_reserved_key() {
        let mut status = json!({"phase":"complete", "model":"demo/model", "reason":"threshold",
            "durationMs":2300, "chars":120, "fallback":true});
        let frame = |value: &Value| {
            json!({"type":"extension_ui_request", "method":"setStatus",
            "statusKey":"nabla.compaction", "statusText":value.to_string()})
        };
        let mut codec = super::super::FrameCodec::new();
        let line = format!("{}\n", frame(&status));
        assert!(matches!(&codec.push_bytes(line.as_bytes())[..],
            [super::super::Frame::Event(super::super::AgentEvent::CompactionStatus { status })]
                if status.fallback && status.duration_ms == 2300));
        let mut other = frame(&status);
        other["statusKey"] = json!("other");
        assert!(project(&other).is_none());
        status["summary"] = json!("private");
        assert!(project(&frame(&status)).is_none());
    }
}
