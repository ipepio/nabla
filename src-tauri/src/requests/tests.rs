use super::*;

fn question(id: &str) -> AgentEvent {
    AgentEvent::ExtensionUiRequest {
        id: id.into(),
        method: "confirm".into(),
        title: Some("Review".into()),
        message: Some("a private command".into()),
        allow_custom: false,
        options: None,
        placeholder: None,
    }
}

#[test]
fn a_ticket_matches_one_question_even_when_two_sessions_use_the_same_rpc_id() {
    let mut inbox = Index::default();
    let first = inbox.insert(10, &question("q")).unwrap();
    let other = inbox.insert(11, &question("q")).unwrap();
    assert!(inbox.insert(10, &question("q")).is_none());
    assert_ne!(first, other);
    assert_eq!(inbox.lookup(&other).unwrap().session, 11);
    assert_eq!(inbox.pending.len(), 2);
    assert!(!inbox.remove(11, Some("unknown")));
    assert!(inbox.remove(10, Some("q")));
    assert!(inbox.lookup(&first).is_none());
    let replacement = inbox.insert(10, &question("q")).unwrap();
    assert_ne!(replacement, first);
    assert!(inbox.lookup(&first).is_none());
    assert!(inbox.lookup(&other).is_some());
}

#[test]
fn the_last_click_survives_a_window_wake_once_and_never_approves() {
    let mut inbox = Index::default();
    let one = inbox.insert(1, &question("a")).unwrap();
    let two = inbox.insert(1, &question("b")).unwrap();
    inbox.review(Some(&one));
    inbox.review(Some(&two));
    assert_eq!(inbox.take_review(), Some(two.clone()));
    assert!(inbox.take_review().is_none());
    assert_eq!(inbox.pending.len(), 2);
    inbox.review(Some(&two));
    assert!(inbox.remove(1, None));
    assert_eq!(inbox.take_review().as_deref(), Some(""));
    assert!(inbox.pending.is_empty());
}

#[test]
fn dismissals_and_unrelated_notifications_have_no_route() {
    assert_eq!(review_ticket("tap", Some("key")), Some("key"));
    assert_eq!(review_ticket(REVIEW, Some("key")), Some("key"));
    assert!(review_ticket("dismiss", Some("key")).is_none());
    assert!(review_ticket("approve", Some("key")).is_none());
    assert!(review_ticket("tap", None).is_none());
}
