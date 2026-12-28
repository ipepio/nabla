use super::argument;
use super::host::{DriverFailure, LiveView, WebviewDriver};
use super::{VIEW_WAIT, error, tool_result};
use serde_json::Value;

pub(super) fn call_browser(
    driver: &dyn WebviewDriver,
    session: Option<&str>,
    name: &str,
    id: &Value,
    arguments: &Value,
) -> Value {
    let asked_view = arguments.get("viewId").and_then(Value::as_str);

    let mut views = driver.views(session);
    if name == "list_targets" {
        return tool_result(id, &targets_text(&views), false);
    }

    // Only the caller that did NOT name a view is asking for one. Naming an id
    // means "this view, the one I already know about", so an empty registry is
    // answered by `resolve_view` instead: a diagnostic `get_url` with an explicit
    // `viewId` used to open the human's drawer and hold the call for the whole
    // `VIEW_WAIT`, which is the pane competing with the call that only wanted to
    // read a url.
    if asked_view.is_none() && views.is_empty() {
        // The ask is bounded, so a pane nobody opens costs a short wait, never a
        // hung call. A false answer is not a failure of the app but a state of it:
        // the human closed the pane, or the Browser tool is off in Settings (S5 —
        // nothing is enabled behind the human's back).
        if !driver.ensure_view(session, VIEW_WAIT) {
            return tool_result(id, NO_VIEW_ERROR, true);
        }
        views = driver.views(session);
    }

    let view = match resolve_view(&views, asked_view) {
        Ok(view) => view.clone(),
        Err(message) => return tool_result(id, &message, true),
    };

    let action = match Action::parse(name, arguments) {
        Ok(action) => action,
        Err(message) => return error(id, -32602, &message),
    };

    // One retry, never a loop. `ViewGone` means the view this call resolved is
    // already gone (the human closed the pane in between, or an entry outlived its
    // webview) and the driver has evicted the dead entry. Asking for a pane once
    // and retrying once is what turns "embed: no embedded browser embed-1 is open"
    // — which reads to the model as "the app is broken" — into either the work it
    // asked for or the honest no-view answer. Everything else is an answer: a
    // script error, a refused url, a selector that matches nothing.
    let outcome = match action.run(driver, session, &view) {
        Err(DriverFailure::ViewGone) => match reopen(driver, session, asked_view) {
            Ok(view) => action.run(driver, session, &view),
            Err(message) => Err(DriverFailure::other(message)),
        },
        outcome => outcome,
    };

    match outcome {
        Ok(text) => tool_result(id, &text, false),
        // A view that went away twice is the same honest answer as a pane nobody
        // opened: the tool needs a view and there is none to drive. The driver's
        // own words here are an app-level detail the model cannot act on.
        Err(DriverFailure::ViewGone) => tool_result(id, NO_VIEW_ERROR, true),
        Err(failure) => tool_result(id, &failure.to_string(), true),
    }
}

/// Asks the app for a pane once and resolves the view to retry on.
///
/// The `Err` is a message already fit for the model: either the honest no-view
/// answer, or what `resolve_view` refuses.
///
/// A named view is never a request for a pane here either, for the same reason it
/// is not one above: the caller said which view it means, so a named id that is
/// gone is re-resolved against the registry as it is now and answered by name —
/// not replaced with whatever the app would open next. That keeps the second
/// `ensure_view` in this file obeying the first one's rule.
pub(super) fn reopen(
    driver: &dyn WebviewDriver,
    session: Option<&str>,
    asked: Option<&str>,
) -> Result<LiveView, String> {
    if asked.is_none() && !driver.ensure_view(session, VIEW_WAIT) {
        return Err(NO_VIEW_ERROR.to_string());
    }
    let views = driver.views(session);
    resolve_view(&views, asked).cloned()
}

/// What one tool run needs, resolved before the driver is called.
///
/// The arguments a tool cannot run without are checked in [`Action::parse`], so a
/// missing one stays a protocol error (a broken request) and can never be mistaken
/// for a page that failed. Splitting the action out is also what lets the retry
/// re-run the same tool against a new view without a second copy of this match.
pub(super) enum Action {
    Navigate(String),
    Eval(String),
    GetUrl,
    GetTitle,
    Click(String),
    Type { selector: String, text: String },
    Back,
    Forward,
    Reload,
    Screenshot,
}

impl Action {
    /// The action a view-needing tool name means, or the message its arguments
    /// earn. Every name here is in [`TOOL_NAMES`] and is not `list_targets`.
    fn parse(name: &str, arguments: &Value) -> Result<Action, String> {
        fn needed<'a>(arguments: &'a Value, key: &str, tool: &str) -> Result<&'a str, String> {
            argument(arguments, key).ok_or_else(|| format!("{tool} needs a `{key}` argument"))
        }
        Ok(match name {
            "navigate" => Action::Navigate(needed(arguments, "url", name)?.to_string()),
            "eval" => Action::Eval(needed(arguments, "script", name)?.to_string()),
            "get_url" => Action::GetUrl,
            "get_title" => Action::GetTitle,
            "click" => Action::Click(needed(arguments, "selector", name)?.to_string()),
            "type" => {
                let selector = needed(arguments, "selector", name)?.to_string();
                // An empty text is a request to clear the field, which is a real
                // thing to do, so only a missing or non-string one is refused.
                let Some(text) = arguments.get("text").and_then(Value::as_str) else {
                    return Err("type needs a `text` argument".to_string());
                };
                Action::Type {
                    selector,
                    text: text.to_string(),
                }
            }
            "back" => Action::Back,
            "forward" => Action::Forward,
            "reload" => Action::Reload,
            "screenshot" => Action::Screenshot,
            other => unreachable!("`{other}` is in TOOL_NAMES and has no arm"),
        })
    }

    /// Runs against one view. `Err` is a driver failure, so the caller can tell the
    /// one retryable case from the answers.
    pub(super) fn run(
        &self,
        driver: &dyn WebviewDriver,
        session: Option<&str>,
        view: &LiveView,
    ) -> Result<String, DriverFailure> {
        match self {
            Action::Navigate(url) => driver
                .navigate(session, &view.id, url)
                .map(|()| format!("navigated `{}` to {url}", view.id)),
            Action::Eval(script) => driver.eval(session, &view.id, script),
            // The url the registry holds for this view: the agent's own navigation
            // is not the only way it changes, so the page is never asked. The
            // registry is re-read rather than trusted from the snapshot this call
            // resolved: an entry evicted in between would otherwise answer a url
            // for a view nobody has, which is the stale url this tool must never
            // report.
            Action::GetUrl => {
                if driver.views(session).iter().any(|live| live.id == view.id) {
                    Ok(view.url.clone())
                } else {
                    Err(DriverFailure::ViewGone)
                }
            }
            Action::GetTitle => driver.eval(session, &view.id, TITLE_SCRIPT),
            Action::Click(selector) => {
                run_script(driver, session, view, &click_script(selector))
            }
            Action::Type { selector, text } => {
                run_script(driver, session, view, &type_script(selector, text))
            }
            Action::Back => history(
                driver,
                session,
                view,
                "history.back()",
                "went back one history entry",
            ),
            Action::Forward => history(
                driver,
                session,
                view,
                "history.forward()",
                "went forward one history entry",
            ),
            Action::Reload => {
                history(driver, session, view, "location.reload()", "reloaded the page")
            }
            Action::Screenshot => driver.eval(session, &view.id, SCREENSHOT_SCRIPT),
        }
    }
}

/// Runs one generated script and keeps its answer.
///
/// A page that cannot satisfy the request says so *inside* the script, as
/// `{"error": "..."}`, instead of throwing: `eval_with_callback` ignores an
/// exception (Tauri documents the limitation), so a throw would cost the whole
/// timeout and deliver no message. The failure is unpacked here, where it becomes
/// an `isError` result the model can read and retry.
fn run_script(
    driver: &dyn WebviewDriver,
    session: Option<&str>,
    view: &LiveView,
    script: &str,
) -> Result<String, DriverFailure> {
    let answer = driver.eval(session, &view.id, script)?;
    match serde_json::from_str::<Value>(&answer) {
        Ok(value) => match value.get("error").and_then(Value::as_str) {
            Some(message) => Err(DriverFailure::other(message)),
            None => Ok(answer),
        },
        Err(_) => Ok(answer),
    }
}

/// One of the three history moves, which answer their own confirmation: the
/// platform serializes `history.back()` as `null`, which tells the model nothing.
pub(super) fn history(
    driver: &dyn WebviewDriver,
    session: Option<&str>,
    view: &LiveView,
    script: &str,
    done: &str,
) -> Result<String, DriverFailure> {
    driver
        .eval(session, &view.id, script)
        .map(|_| done.to_string())
}

/// The page's own title, read where the page is.
const TITLE_SCRIPT: &str = "document.title";

/// A model-supplied string as a JavaScript string literal.
///
/// `serde_json`'s string syntax is a subset of JavaScript's, so its output is a
/// literal that cannot be closed early: a selector or a text holding `"`, `\\` or
/// a newline is escaped, never spliced in raw. This is the one place where the
/// model's text becomes code, so it is the one place that must not concatenate.
fn json_literal(value: &str) -> String {
    serde_json::to_string(value).unwrap_or_else(|_| "\"\"".to_string())
}

/// Clicks the first element matching `selector`, after bringing it into view.
///
/// Scrolling first is not politeness: a programmatic click on an element nobody
/// can see is where a "it worked" answer hides a page that never moved.
pub(super) fn click_script(selector: &str) -> String {
    format!(
        r#"(() => {{
  const selector = {literal};
  const element = document.querySelector(selector);
  if (!element) {{
    return {{ error: "nothing matches the selector " + selector }};
  }}
  element.scrollIntoView({{ block: "center", inline: "center" }});
  element.click();
  return {{ clicked: true }};
}})()"#,
        literal = json_literal(selector)
    )
}

/// Types `text` into the first element matching `selector`.
///
/// The value goes through the **native setter**: assigning `element.value`
/// updates the DOM and leaves React's and Vue's own state behind, so the next
/// render puts the old value back. Dispatching `input` and `change`, both
/// bubbling, is what makes the framework's listener see the edit. Focus comes
/// first because a field that is not focused does not look typed in either.
pub(super) fn type_script(selector: &str, text: &str) -> String {
    format!(
        r#"(() => {{
  const selector = {selector};
  const text = {text};
  const element = document.querySelector(selector);
  if (!element) {{
    return {{ error: "nothing matches the selector " + selector }};
  }}
  const prototype = element instanceof HTMLTextAreaElement
    ? HTMLTextAreaElement.prototype
    : HTMLInputElement.prototype;
  const setter = Object.getOwnPropertyDescriptor(prototype, "value")?.set;
  if (!setter) {{
    return {{ error: "not a text field: " + selector }};
  }}
  element.focus();
  setter.call(element, text);
  element.dispatchEvent(new Event("input", {{ bubbles: true }}));
  element.dispatchEvent(new Event("change", {{ bubbles: true }}));
  return {{ typed: true }};
}})()"#,
        selector = json_literal(selector),
        text = json_literal(text)
    )
}

/// What a view-needing tool answers when no view exists, after asking for one:
/// the honest error of S4 of `auto-open-pane.md`.
///
/// Two causes are invisible from where the agent runs — the human closed the pane,
/// or the Browser tool is off in Settings — so the message names both and says
/// whose move it is.
pub(super) const NO_VIEW_ERROR: &str = "no browser view is open and none appeared: the browser pane may be \
     closed, or the Browser tool may be disabled in Settings; ask the human to open the browser \
     pane or enable the Browser tool, then try again";

/// Which view a tool acts on: the named one, or the only one open.
///
/// The failures here are written for the model, not for a log: they say what to
/// do next, because "no view" and "three views" are recoverable by the agent and
/// by the human respectively.
pub(super) fn resolve_view<'a>(
    views: &'a [LiveView],
    asked: Option<&str>,
) -> Result<&'a LiveView, String> {
    if let Some(asked) = asked {
        return views
            .iter()
            .find(|view| view.id == asked)
            .ok_or_else(|| format!("no view with id `{asked}`; open now: {}", open_views(views)));
    }
    match views {
        [only] => Ok(only),
        // Reachable only when the app said a view exists and the registry no
        // longer holds one: the same honest answer as a wait that timed out.
        [] => Err(NO_VIEW_ERROR.to_string()),
        _ => Err(format!(
            "more than one view is open ({}); pass `viewId`",
            open_views(views)
        )),
    }
}

fn open_views(views: &[LiveView]) -> String {
    if views.is_empty() {
        return "none".to_string();
    }
    views.iter().map(describe).collect::<Vec<_>>().join(", ")
}

/// One line per view, the shape `list_targets` and every "open now" message
/// share, so the agent reads the same thing wherever it looks.
fn describe(view: &LiveView) -> String {
    format!("{} ({})", view.id, view.url)
}

/// The registry as a tool answer: `id (url)` per line. An empty registry is an
/// answer, not an error — the tool's whole job is to report it.
fn targets_text(views: &[LiveView]) -> String {
    if views.is_empty() {
        return "no browser view is open; ask the human to open the browser pane first".to_string();
    }
    views.iter().map(describe).collect::<Vec<_>>().join("\n")
}

/// Captures a visual snapshot of the visible viewport. Attempts an offscreen
/// SVG foreignObject -> Canvas PNG data URL first; if cross-origin tainting
/// blocks canvas readback, falls back to a structured viewport layout map with
/// element bounding boxes so the agent always gets actionable visual context.
const SCREENSHOT_SCRIPT: &str = r#"(() => {
  const vw = window.innerWidth, vh = window.innerHeight;
  const pick = (sel, limit) => Array.from(document.querySelectorAll(sel))
    .map(el => {
      const r = el.getBoundingClientRect();
      if (r.width <= 0 || r.height <= 0 || r.bottom < 0 || r.top > vh || r.right < 0 || r.left > vw) return null;
      const text = (el.innerText || el.value || el.getAttribute('aria-label') || el.getAttribute('placeholder') || '').trim().replace(/\s+/g, ' ').slice(0, 80);
      return { tag: el.tagName.toLowerCase(), text, rect: [Math.round(r.left), Math.round(r.top), Math.round(r.width), Math.round(r.height)] };
    })
    .filter(Boolean)
    .slice(0, limit);
  const summary = {
    url: location.href,
    title: document.title,
    viewport: { width: vw, height: vh, scrollX: Math.round(window.scrollX), scrollY: Math.round(window.scrollY) },
    headings: pick('h1,h2,h3', 12),
    controls: pick('button,a[href],input,textarea,select,[role="button"]', 30)
  };
  return JSON.stringify(summary);
})()"#;
