//! One local approval for one already prepared operation. The command stays
//! with its Rust caller; the chat can only return a decision for a live ticket.
use super::origin::Origin;
use crate::commands::{AgentEventEnvelope, AppState};
use crate::rpc::{AgentEvent, UiAnswer};
use std::sync::{Mutex, mpsc};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager};

pub(crate) const PREFIX: &str = "local-admin:";
const DECLINED: &str =
    "Approval declined, expired or changed. Nothing was run. Do not retry automatically.";
const WAIT: Duration = Duration::from_secs(60);

struct Ticket {
    session: i64,
    id: String,
    deadline: Instant,
    // Once approved there is no second answer, but Stop can still revoke
    // the decision until the actual spawn is serialized below.
    reply: Option<mpsc::Sender<bool>>,
}

#[derive(Default)]
pub(crate) struct Pending(Mutex<Option<Ticket>>);

impl Pending {
    fn begin(
        &self,
        session: i64,
        id: String,
        deadline: Instant,
    ) -> Result<mpsc::Receiver<bool>, String> {
        let mut slot = self.0.lock().map_err(|_| DECLINED)?;
        if slot.is_some() {
            return Err("An approval is already pending".into());
        }
        let (reply, rx) = mpsc::channel();
        *slot = Some(Ticket {
            session,
            id,
            deadline,
            reply: Some(reply),
        });
        Ok(rx)
    }

    pub(crate) fn answer(&self, session: i64, id: &str, answer: &UiAnswer) -> Result<(), String> {
        let allowed = match answer {
            UiAnswer::Confirmed { confirmed } => *confirmed,
            UiAnswer::Cancelled { cancelled: true } => false,
            _ => return Err("A local approval requires an explicit decision".into()),
        };
        let mut slot = self.0.lock().map_err(|_| DECLINED)?;
        let ticket = slot.as_mut().ok_or(DECLINED)?;
        if ticket.session != session || ticket.id != id || Instant::now() >= ticket.deadline {
            return Err(DECLINED.into());
        }
        let sender = ticket.reply.take().ok_or(DECLINED)?;
        if !allowed {
            slot.take();
        }
        sender.send(allowed).map_err(|_| DECLINED.into())
    }

    fn launch<T>(&self, id: &str, spawn: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
        let mut slot = self.0.lock().map_err(|_| DECLINED)?;
        let ticket = slot.as_ref().ok_or(DECLINED)?;
        if ticket.id != id || ticket.reply.is_some() || Instant::now() >= ticket.deadline {
            return Err(DECLINED.into());
        }
        slot.take();
        let result = spawn();
        drop(slot);
        result
    }

    pub(crate) fn cancel(&self, session: i64) {
        // Dropping the sender also wakes the waiting worker on stop or exit.
        if let Ok(mut slot) = self.0.lock()
            && slot.as_ref().is_some_and(|t| t.session == session)
        {
            slot.take();
        }
    }
}

fn live_chat(app: &AppHandle, origin: Origin<'_>) -> Result<(), String> {
    let session = origin.session;
    let state = app.try_state::<AppState>().ok_or(DECLINED)?;
    let row = state
        .store
        .session_by_id(session)
        .ok()
        .flatten()
        .ok_or(DECLINED)?;
    let key = session.to_string();
    if row.is_task()
        || row.parent_session_id.is_some()
        || !(state.acp.owns_approval(&key, origin.header)
            || state.runtime.owns_approval(&key, origin.header))
    {
        return Err("Administrator requests require a live, local chat.".into());
    }
    Ok(())
}

pub(super) struct Permit<'a> {
    app: &'a AppHandle,
    origin: Origin<'a>,
    id: String,
}
impl Drop for Permit<'_> {
    fn drop(&mut self) {
        self.app.state::<Pending>().cancel(self.origin.session);
    }
}
impl Permit<'_> {
    pub(super) fn spawn(
        self,
        command: &mut std::process::Command,
    ) -> Result<std::process::Child, String> {
        live_chat(self.app, self.origin)?;
        self.app.state::<Pending>().launch(&self.id, || {
            command
                .spawn()
                .map_err(|e| format!("Native authorization unavailable: {e}"))
        })
    }
}

pub(super) fn confirm<'a>(
    app: &'a AppHandle,
    origin: Origin<'a>,
    description: &str,
) -> Result<Permit<'a>, String> {
    let session = origin.session;
    live_chat(app, origin)?;
    let mut random = [0u8; 16];
    getrandom::fill(&mut random).map_err(|_| DECLINED)?;
    let id = format!("{PREFIX}{:032x}", u128::from_le_bytes(random));
    let key = session.to_string();
    let pending = app.state::<Pending>();
    let deadline = Instant::now() + WAIT;
    let rx = pending.begin(session, id.clone(), deadline)?;
    let question = AgentEvent::ExtensionUiRequest {
        id: id.clone(),
        method: "local_admin".into(),
        title: Some("Nabla — Administrator authorization".into()),
        message: Some(description.to_owned()),
        options: None,
        placeholder: None,
        allow_custom: false,
    };
    // Use the ordinary stack and pending-request centre, not the remote event fanout.
    let emit = |event: &AgentEvent| {
        app.emit_to(
            "main",
            "agent-event",
            AgentEventEnvelope {
                session_id: &key,
                event,
            },
        )
    };
    crate::requests::observe(app, &key, &question);
    let response = if emit(&question).is_ok() {
        rx.recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .ok()
    } else {
        None
    };
    crate::requests::settle(app, session, Some(&id));
    if response != Some(true) {
        pending.cancel(session);
        if response.is_none() {
            let _ = emit(&AgentEvent::LocalApprovalExpired { id });
        }
        return Err(DECLINED.into());
    }
    Ok(Permit { app, origin, id })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn local_consent_is_bound_to_session_ticket_deadline_and_exactly_one_decision() {
        let gate = Pending::default();
        let yes = UiAnswer::Confirmed { confirmed: true };
        let rx = gate.begin(1, "only".into(), Instant::now() + WAIT).unwrap();
        assert!(
            gate.begin(1, "second".into(), Instant::now() + WAIT)
                .is_err()
        );
        assert!(gate.answer(2, "only", &yes).is_err());
        assert!(gate.answer(1, "stale", &yes).is_err());
        assert!(
            gate.answer(
                1,
                "only",
                &UiAnswer::Value {
                    value: "yes".into()
                }
            )
            .is_err()
        );
        assert!(
            gate.answer(1, "only", &UiAnswer::Cancelled { cancelled: false })
                .is_err()
        );
        gate.cancel(2);
        assert!(rx.try_recv().is_err());
        gate.answer(1, "only", &yes).unwrap();
        assert!(rx.try_recv().unwrap());
        assert!(gate.answer(1, "only", &yes).is_err());
        gate.launch("only", || Ok(())).unwrap();
        assert!(gate.launch("only", || Ok(())).is_err());
        let late = gate.begin(1, "late".into(), Instant::now()).unwrap();
        assert!(gate.answer(1, "late", &yes).is_err());
        gate.cancel(1);
        assert_eq!(late.try_recv(), Err(mpsc::TryRecvError::Disconnected));
    }
    #[test]
    fn stop_between_allow_and_launch_revokes_the_decision() {
        let gate = Pending::default();
        let rx = gate
            .begin(1, "pending".into(), Instant::now() + WAIT)
            .unwrap();
        assert!(gate.launch("pending", || Ok(())).is_err());
        gate.answer(1, "pending", &UiAnswer::Confirmed { confirmed: true })
            .unwrap();
        assert!(rx.try_recv().unwrap());
        gate.cancel(1);
        assert!(
            gate.launch::<()>("pending", || panic!("must never launch"))
                .is_err()
        );
    }
    #[test]
    fn cancel_and_stop_never_grant_the_command() {
        let gate = Pending::default();
        for decision in [
            UiAnswer::Cancelled { cancelled: true },
            UiAnswer::Confirmed { confirmed: false },
        ] {
            let rx = gate.begin(5, "one".into(), Instant::now() + WAIT).unwrap();
            gate.answer(5, "one", &decision).unwrap();
            assert!(!rx.try_recv().unwrap());
        }
        let rx = gate.begin(5, "two".into(), Instant::now() + WAIT).unwrap();
        gate.cancel(5);
        assert_eq!(rx.try_recv(), Err(mpsc::TryRecvError::Disconnected));
        assert!(
            gate.answer(5, "two", &UiAnswer::Confirmed { confirmed: true })
                .is_err()
        );
    }
}
