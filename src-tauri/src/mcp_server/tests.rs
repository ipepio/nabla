use super::*;
use crate::embed::EmbedError;
use crate::websearch::Searcher;
use crate::websearch::{SearchGateway, SearchHit};
use std::collections::VecDeque;
use std::io::{Read, Write};
use std::sync::Arc;
use std::sync::Mutex;
use std::time::Duration;
use std::time::Instant;

/// A driver that records what it was asked and answers what the test set.
///
/// Its registry is mutable for one reason: a scripted `ViewGone` must remove
/// the entry it answered for, because that is what the real driver does before
/// it reports the failure. A fake that kept the dead entry would let a retry
/// hit the same view again and prove nothing.
type OpenedTool = (Option<String>, String, Option<String>);

struct FakeDriver {
    views: Mutex<Vec<LiveView>>,
    navigated: Mutex<Vec<(String, String)>>,
    evaluated: Mutex<Vec<(String, String)>>,
    /// What successive `navigate` calls answer, in order; the last entry
    /// repeats, so a one-entry script means "every call answers this".
    navigate_answers: Mutex<VecDeque<Result<(), DriverFailure>>>,
    /// Same rule for `eval`.
    eval_answers: Mutex<VecDeque<Result<String, DriverFailure>>>,
    /// What the app registers when a tool asks for a pane. Empty is the
    /// human keeping the pane closed, or the Browser tool being off.
    opens: Vec<LiveView>,
    /// The views `opens` has registered so far.
    opened: Mutex<Vec<LiveView>>,
    /// Every `ensure_view` call, with the session it named and the timeout.
    ensured: Mutex<Vec<(Option<String>, Duration)>>,
    /// Documents the app was asked to open, with the owning session.
    opened_documents: Mutex<Vec<(Option<String>, String)>>,
    /// Tools the app was asked to open, with the owning session.
    opened_tools: Mutex<Vec<OpenedTool>>,
    /// The session argument of every `views` call.
    view_sessions: Mutex<Vec<Option<String>>>,
}

/// The next scripted answer: entries are popped in order and the last one
/// repeats, so a script of one means "always", and an empty script is the
/// type's own fallback.
fn next_answer<T: Clone>(answers: &Mutex<VecDeque<T>>, fallback: T) -> T {
    let mut answers = answers.lock().expect("the answer script");
    if answers.len() > 1 {
        answers.pop_front().expect("a queued answer")
    } else {
        answers.front().cloned().unwrap_or(fallback)
    }
}

impl FakeDriver {
    fn with_views(views: Vec<LiveView>) -> FakeDriver {
        FakeDriver {
            views: Mutex::new(views),
            navigated: Mutex::new(Vec::new()),
            evaluated: Mutex::new(Vec::new()),
            navigate_answers: Mutex::new(VecDeque::from([Ok(())])),
            eval_answers: Mutex::new(VecDeque::from([Ok("\"ok\"".to_string())])),
            opens: Vec::new(),
            opened: Mutex::new(Vec::new()),
            ensured: Mutex::new(Vec::new()),
            opened_documents: Mutex::new(Vec::new()),
            opened_tools: Mutex::new(Vec::new()),
            view_sessions: Mutex::new(Vec::new()),
        }
    }

    fn one() -> FakeDriver {
        FakeDriver::with_views(vec![LiveView {
            id: "embed-1".to_string(),
            url: "https://example.com/".to_string(),
        }])
    }

    /// No view open, and a UI that registers `opens` when it is asked.
    fn opening(opens: Vec<LiveView>) -> FakeDriver {
        FakeDriver {
            opens,
            ..FakeDriver::with_views(Vec::new())
        }
    }

    /// How many times a tool asked the app for a pane.
    fn asks(&self) -> usize {
        self.ensured.lock().unwrap().len()
    }

    /// What successive `eval` calls answer; the last one repeats.
    fn answer_eval(&self, answer: Result<String, DriverFailure>) {
        *self.eval_answers.lock().unwrap() = VecDeque::from([answer]);
    }

    /// What successive `navigate` calls answer; the last one repeats.
    fn answer_navigate(&self, answers: impl IntoIterator<Item = Result<(), DriverFailure>>) {
        *self.navigate_answers.lock().unwrap() = answers.into_iter().collect();
    }

    /// What the real driver does with a `ViewGone`: the dead entry leaves the
    /// registry before the failure is answered.
    fn evict(&self, view_id: &str) {
        self.views.lock().unwrap().retain(|view| view.id != view_id);
    }

    /// The views the app registers once a tool asks for a pane, on an open
    /// registry: the shape of "the human closed the pane and the tool asked for
    /// it again".
    fn with_pane(mut self, opens: Vec<LiveView>) -> FakeDriver {
        self.opens = opens;
        self
    }

    /// Every id the fake's own registry holds, dead entries included or not.
    fn registered(&self) -> Vec<String> {
        self.views
            .lock()
            .unwrap()
            .iter()
            .map(|view| view.id.clone())
            .collect()
    }
}

impl DesktopAccess for FakeDriver {
    fn open_document(&self, session: Option<&str>, path: &str) {
        self.opened_documents
            .lock()
            .unwrap()
            .push((session.map(str::to_string), path.to_string()));
    }

    fn open_tool(&self, session: Option<&str>, tool: &str, path: Option<&str>) {
        self.opened_tools.lock().unwrap().push((
            session.map(str::to_string),
            tool.to_string(),
            path.map(str::to_string),
        ));
    }
}
impl TerminalAccess for FakeDriver {}
impl MemoryAccess for FakeDriver {}
impl AgentPaths for FakeDriver {}
impl WorkspaceAccess for FakeDriver {}
impl ToolHost for FakeDriver {}

impl WebviewDriver for FakeDriver {
    fn views(&self, session: Option<&str>) -> Vec<LiveView> {
        self.view_sessions
            .lock()
            .unwrap()
            .push(session.map(str::to_string));
        let mut views = self.views.lock().unwrap().clone();
        views.extend(self.opened.lock().unwrap().iter().cloned());
        views
    }

    fn ensure_view(&self, session: Option<&str>, timeout: Duration) -> bool {
        self.ensured
            .lock()
            .unwrap()
            .push((session.map(str::to_string), timeout));
        if self.opens.is_empty() {
            return false;
        }
        self.opened
            .lock()
            .unwrap()
            .extend(self.opens.iter().cloned());
        true
    }

    fn navigate(
        &self,
        _session: Option<&str>,
        view_id: &str,
        url: &str,
    ) -> Result<(), DriverFailure> {
        self.navigated
            .lock()
            .unwrap()
            .push((view_id.to_string(), url.to_string()));
        let answer = next_answer(&self.navigate_answers, Ok(()));
        if answer == Err(DriverFailure::ViewGone) {
            self.evict(view_id);
        }
        answer
    }

    fn eval(
        &self,
        _session: Option<&str>,
        view_id: &str,
        script: &str,
    ) -> Result<String, DriverFailure> {
        self.evaluated
            .lock()
            .unwrap()
            .push((view_id.to_string(), script.to_string()));
        let answer = next_answer(
            &self.eval_answers,
            Err(DriverFailure::other("the fake has no answer left")),
        );
        if answer == Err(DriverFailure::ViewGone) {
            self.evict(view_id);
        }
        answer
    }
}

// ── the `web_search` seam, scripted ───────────────────────────────────

/// What the fake gateway and the searchers it hands out share: the scripted
/// answers, and the record of what was asked.
///
/// `searcher()` is the only way the dispatcher can obtain something that could
/// send a request, so counting those calls is what proves these tests stay
/// offline — no instance is contacted, at any point.
#[derive(Default)]
struct SearchScript {
    /// One answer per attempt, in order; the last one repeats.
    answers: Mutex<VecDeque<Result<Vec<SearchHit>, String>>>,
    /// Every instance the dispatcher asked a searcher for, in order.
    asked: Mutex<Vec<String>>,
    /// Every (query, limit) a searcher was actually run with.
    calls: Mutex<Vec<(String, usize)>>,
}

struct FakeSearch {
    enabled: bool,
    instance: String,
    script: Arc<SearchScript>,
}

impl FakeSearch {
    /// A fresh install: off, no instance, nothing asked.
    fn off() -> FakeSearch {
        FakeSearch {
            enabled: false,
            instance: String::new(),
            script: Arc::default(),
        }
    }

    /// On, with the instance the human typed in Settings.
    fn configured(instance: &str) -> FakeSearch {
        FakeSearch {
            enabled: true,
            instance: instance.to_string(),
            script: Arc::default(),
        }
    }

    /// On, with no instance: the public-list path.
    fn any_public() -> FakeSearch {
        FakeSearch {
            enabled: true,
            instance: String::new(),
            script: Arc::default(),
        }
    }

    fn answering(
        self,
        answers: impl IntoIterator<Item = Result<Vec<SearchHit>, String>>,
    ) -> FakeSearch {
        *self.script.answers.lock().unwrap() = answers.into_iter().collect();
        self
    }

    /// The instances the dispatcher asked a searcher for, in order: the
    /// attempts, one per instance tried.
    fn asked(&self) -> Vec<String> {
        self.script.asked.lock().unwrap().clone()
    }

    /// The (query, limit) each attempt was run with.
    fn calls(&self) -> Vec<(String, usize)> {
        self.script.calls.lock().unwrap().clone()
    }
}

impl SearchGateway for FakeSearch {
    fn enabled(&self) -> bool {
        self.enabled
    }

    fn instance(&self) -> String {
        self.instance.clone()
    }

    fn searcher(&self, instance: &str) -> Box<dyn Searcher> {
        self.script.asked.lock().unwrap().push(instance.to_string());
        Box::new(ScriptedSearcher {
            script: self.script.clone(),
        })
    }
}

/// One attempt. It answers from the script and records what it was asked; it
/// cannot build a request at all, which is the point.
struct ScriptedSearcher {
    script: Arc<SearchScript>,
}

impl Searcher for ScriptedSearcher {
    fn search(&self, query: &str, limit: usize) -> Result<Vec<SearchHit>, String> {
        self.script
            .calls
            .lock()
            .unwrap()
            .push((query.to_string(), limit));
        let mut answers = self.script.answers.lock().unwrap();
        if answers.len() > 1 {
            answers.pop_front().expect("a queued answer")
        } else {
            answers
                .front()
                .cloned()
                .unwrap_or_else(|| Err("the fake has no answer left".to_string()))
        }
    }
}

/// The dispatcher as the view tools see it: a gateway that reads OFF, so no
/// test can reach the network by accident. The `web_search` tests call
/// `super::dispatch` with their own scripted gateway.
fn dispatch(driver: &dyn ToolHost, request: &Value) -> Option<Value> {
    super::dispatch(driver, &crate::websearch::NoSearch, request)
}

/// The dispatcher with a caller session, as the HTTP binding calls it.
fn dispatch_for_session(
    driver: &dyn ToolHost,
    request: &Value,
    session: Option<&str>,
) -> Option<Value> {
    super::dispatch_for(driver, &crate::websearch::NoSearch, request, session)
}

fn request(method: &str, params: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": 7, "method": method, "params": params })
}

mod browser;
mod catalog;
mod recovery;
mod terminal;
mod transport;
mod web_search;
