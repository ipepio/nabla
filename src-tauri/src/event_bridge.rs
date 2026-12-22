//! Coalesce adjacent text fragments before Tauri serializes them. Never batch
//! boundaries: a tool, question, status or terminal event flushes its own key.
use crate::process::EventSink;
use crate::rpc::AgentEvent;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[derive(Default)]
struct Batches {
    serial: u64,
    pending: HashMap<String, (u64, AgentEvent)>,
}

/// The store consumes metrics and step boundaries. Full results have already
/// crossed the bridge on tool_execution_end; agent_end is only a boundary.
fn project(event: &AgentEvent) -> std::borrow::Cow<'_, AgentEvent> {
    use serde_json::json;
    use std::borrow::Cow;
    match event {
        AgentEvent::AgentEnd { .. } => Cow::Owned(AgentEvent::AgentEnd { messages: vec![] }),
        AgentEvent::TurnEnd {
            message,
            tool_results,
            stop_reason,
            error_message,
        } => Cow::Owned(AgentEvent::TurnEnd {
            message: json!({"usage":message.get("usage")}),
            tool_results: tool_results
                .iter()
                .map(|r| json!({"toolCallId":r.get("toolCallId")}))
                .collect(),
            stop_reason: stop_reason.clone(),
            error_message: error_message.clone(),
        }),
        _ => Cow::Borrowed(event),
    }
}

impl Batches {
    fn push(&mut self, id: &str, event: &AgentEvent, emit: &EventSink) -> Option<u64> {
        let slice = match event {
            AgentEvent::MessageUpdate {
                assistant_message_event: s,
                ..
            } if matches!(s.kind.as_str(), "text_delta" | "thinking_delta")
                && s.delta.is_some() =>
            {
                Some(s)
            }
            _ => None,
        };
        if let Some(next) = slice
            && let Some((
                _,
                AgentEvent::MessageUpdate {
                    assistant_message_event: prev,
                    ..
                },
            )) = self.pending.get_mut(id)
            && prev.kind == next.kind
            && prev.content_index == next.content_index
            && let (Some(text), Some(delta)) = (&mut prev.delta, &next.delta)
            && text.len() + delta.len() <= 64 * 1024
        {
            text.push_str(delta);
            return None;
        }
        if let Some((_, pending)) = self.pending.remove(id) {
            emit(id, &pending);
        }
        if slice.is_none() {
            emit(id, &project(event));
            return None;
        }
        self.serial = self.serial.wrapping_add(1);
        self.pending
            .insert(id.to_owned(), (self.serial, event.clone()));
        Some(self.serial)
    }

    fn flush(&mut self, id: &str, serial: u64, emit: &EventSink) {
        if self
            .pending
            .get(id)
            .is_some_and(|(ticket, _)| *ticket == serial)
            && let Some((_, pending)) = self.pending.remove(id)
        {
            emit(id, &pending);
        }
    }
}

pub(crate) fn batched(emit: EventSink) -> EventSink {
    let batches = Arc::new(Mutex::new(Batches::default()));
    Arc::new(move |id, event| {
        let ticket = batches
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(id, event, &emit);
        if let Some(ticket) = ticket {
            let (id, batches, emit) = (id.to_owned(), batches.clone(), emit.clone());
            tauri::async_runtime::spawn(async move {
                tokio::time::sleep(Duration::from_millis(20)).await;
                batches
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .flush(&id, ticket, &emit);
            });
        }
    })
}

/// Project explicitly: raw tool arguments, results, auth dialogs and stderr never travel on this bus.
pub(crate) fn remote_projection(event: &AgentEvent) -> Option<serde_json::Value> {
    use AgentEvent::*;
    use serde_json::json;
    Some(match event {
        MessageUpdate {
            assistant_message_event: s,
            ..
        } if matches!(s.kind.as_str(), "text_delta" | "thinking_delta") => {
            let delta = s.delta.as_deref()?;
            if delta.len() > 65536 {
                json!({"type":"resync_required"})
            } else {
                json!({"type":s.kind,"delta":delta})
            }
        }
        ToolExecutionStart { tool_name, .. } | ToolExecutionUpdate { tool_name, .. } => {
            json!({"type":"tool","toolName":tool_name.chars().take(128).collect::<String>()})
        }
        ToolExecutionEnd { .. } => json!({"type":"tool_end"}),
        ProcessStatus { status, .. } => json!({"type":"status","status":status}),
        ProcessExit { .. } => json!({"type":"process_exit"}),
        ExtensionUiRequest { .. } => json!({"type":"questions"}),
        AgentStart | TurnStart => json!({"type":"agent_start"}),
        AgentEnd { .. } | TurnEnd { .. } => json!({"type":"boundary"}),
        ThinkingLevelChanged { .. } => json!({"type":"model"}),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn remote_projection_omits_raw_tools_admin_and_stderr() {
        let event = AgentEvent::ToolExecutionStart {
            tool_call_id: "t".into(),
            tool_name: "bash".into(),
            args: json!({"text":"secret"}),
        };
        let remote = remote_projection(&event).unwrap();
        assert_eq!(remote["toolName"], "bash");
        assert!(!remote.to_string().contains("secret"));
        let exit = AgentEvent::ProcessExit {
            code: None,
            stderr_tail: vec!["secret".into()],
        };
        assert!(
            !remote_projection(&exit)
                .unwrap()
                .to_string()
                .contains("secret")
        );
        assert_eq!(remote_projection(&delta(1, "x")).unwrap()["delta"], "x");
    }

    fn delta(index: usize, text: &str) -> AgentEvent {
        serde_json::from_value(json!({"type":"message_update", "assistantMessageEvent":
            {"type":"text_delta", "contentIndex":index, "delta":text}}))
        .unwrap()
    }

    #[test]
    fn batching_respects_sessions_blocks_and_stale_timers() {
        let mut batches = Batches::default();
        let log = Arc::new(Mutex::new(Vec::new()));
        let out = log.clone();
        let emit: EventSink =
            Arc::new(move |id, event| out.lock().unwrap().push((id.to_owned(), event.clone())));
        let old = batches.push("a", &delta(0, "x"), &emit).unwrap();
        let b = batches.push("b", &delta(0, "b"), &emit).unwrap();
        for _ in 1..1000 {
            assert!(batches.push("a", &delta(0, "x"), &emit).is_none());
        }
        batches.push("a", &delta(1, "!"), &emit);
        batches.flush("a", old, &emit);
        assert_eq!(log.lock().unwrap().len(), 1);
        batches.push("a", &AgentEvent::TurnStart, &emit);
        batches.flush("b", b, &emit);
        assert_eq!(
            *log.lock().unwrap(),
            vec![
                ("a".into(), delta(0, &"x".repeat(1000))),
                ("a".into(), delta(1, "!")),
                ("a".into(), AgentEvent::TurnStart),
                ("b".into(), delta(0, "b")),
            ]
        );
    }

    #[test]
    fn terminal_payload_drops_repeated_bodies_but_preserves_metrics_and_tool_count() {
        let event: AgentEvent = serde_json::from_value(json!({"type":"turn_end",
            "message":{"content":"x".repeat(1000000),"usage":{"totalTokens":42}},
            "toolResults":[{"content":"large","toolCallId":"t1"}]}))
        .unwrap();
        let compact = serde_json::to_value(project(&event)).unwrap();
        assert_eq!(compact["message"]["usage"]["totalTokens"], 42);
        assert_eq!(compact["toolResults"][0]["toolCallId"], "t1");
        assert!(compact.to_string().len() < 200);
    }
}
