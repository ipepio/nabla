use crate::store::{SessionNew, Store};

#[test]
fn task_history_is_addressable_but_not_an_ordinary_chat() {
    let store = Store::open(std::path::Path::new(":memory:")).unwrap();
    let ws = store.add_workspace("/tmp/example", None).unwrap();
    let add = |file: &str| {
        store
            .upsert_session(&SessionNew {
                workspace_id: ws.id,
                pi_session_path: format!("/profile/sessions/{file}.jsonl"),
                title: None,
                model: None,
                started_at: "2026-03-04T00:00:00Z".to_string(),
                updated_at: "2026-03-04T00:00:00Z".to_string(),
            })
            .unwrap()
    };
    let chat = add("1-123");
    let task = add("task-abcdef1234567890abcdef1234567890");
    assert_eq!(store.session_by_id(task.id).unwrap(), Some(task));
    assert_eq!(
        store.list_sessions(ws.id).unwrap(),
        std::slice::from_ref(&chat)
    );
    assert_eq!(store.list_all_top_sessions().unwrap(), [chat]);
}
