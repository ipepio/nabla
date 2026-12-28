use serde_json::{Value, json};

/// Every tool this server offers, in catalog order. Kept as data so a name that
/// is listed but not dispatched (or the reverse) fails a test instead of the
/// model's next call.
pub(super) const TOOL_NAMES: [&str; 32] = [
    "navigate",
    "eval",
    "get_url",
    "get_title",
    "click",
    "type",
    "back",
    "forward",
    "reload",
    "screenshot",
    "export_docx",
    "open_document",
    "get_open_document",
    "web_search",
    "memory_save",
    "memory_search",
    "memory_forget",
    "terminal_list",
    "terminal_read",
    "terminal_write",
    "open_tool",
    "session_context",
    "subagent_list",
    "subagent_run",
    "worktree_list",
    "worktree_create",
    "worktree_remove",
    "skill_list",
    "skill_get",
    "admin_action",
    "admin_sudo",
    "list_targets",
];

pub(super) const GET_OPEN_DOCUMENT: &str = "get_open_document";

pub(super) const SESSION_CONTEXT: &str = "session_context";
pub(super) const SUBAGENT_LIST: &str = "subagent_list";
pub(super) const SUBAGENT_RUN: &str = "subagent_run";
pub(super) const WORKTREE_LIST: &str = "worktree_list";
pub(super) const WORKTREE_CREATE: &str = "worktree_create";
pub(super) const WORKTREE_REMOVE: &str = "worktree_remove";
pub(super) const SKILL_LIST: &str = "skill_list";
pub(super) const SKILL_GET: &str = "skill_get";

/// S3 of `web-search.md`: the tool name. A constant because the catalog, the
/// dispatch and the tests must all spell it the same way.
pub(super) const WEB_SEARCH: &str = "web_search";

/// Local Markdown → Word (`.docx`) export tool name.
pub(super) const EXPORT_DOCX: &str = "export_docx";

/// Opens a Markdown document in Nabla's right-hand Document editor/preview drawer.
pub(super) const OPEN_DOCUMENT: &str = "open_document";

/// Persistent agent memory MCP tool names (`memory.db`).
pub(super) const MEMORY_SAVE: &str = "memory_save";
pub(super) const MEMORY_SEARCH: &str = "memory_search";
pub(super) const MEMORY_FORGET: &str = "memory_forget";

/// Right tool drawer & live Terminal PTY control MCP tool names.
pub(super) const TERMINAL_LIST: &str = "terminal_list";
pub(super) const TERMINAL_READ: &str = "terminal_read";
pub(super) const TERMINAL_WRITE: &str = "terminal_write";
pub(super) const OPEN_TOOL: &str = "open_tool";

/// The catalog. The schemas are what the model sees, so every field is
/// described: a bare `{"type":"object"}` makes the model guess.
///
/// `required` is declared on all ten and empty on the six tools that genuinely
/// demand nothing (`viewId` is the common case omitted), because a schema that
/// lies about its inputs is worse than one with an empty list.
pub(super) fn tool_catalog() -> Vec<Value> {
    vec![
        json!({
            "name": "navigate",
            "description": "Open a url in the embedded browser view the human is looking at (automatically opens the Browser tab if closed). \
                            Accepts http, https and about:blank only. Call this whenever the user asks to open, enter, or interact \
                            with a website or web app (SPAs, forms, authenticated sessions). For read-only lookups of public repos, \
                            APIs, or docs, prefer `web_search`, `curl`, `gh`, or `git`.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "url": { "type": "string", "description": "The page to open." },
                    "viewId": {
                        "type": "string",
                        "description": "Which view, when more than one is open. Omit for the only one."
                    }
                },
                "required": ["url"]
            }
        }),
        json!({
            "name": "eval",
            "description": "Run JavaScript in the embedded browser view and return its result as JSON. \
                            Use it to read the DOM, click, type or scroll.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "script": {
                        "type": "string",
                        "description": "The script. Answer what you need: the last expression is the result."
                    },
                    "viewId": {
                        "type": "string",
                        "description": "Which view, when more than one is open. Omit for the only one."
                    }
                },
                "required": ["script"]
            }
        }),
        json!({
            "name": "get_url",
            "description": "The url the browser view is showing, as the app's own registry knows it. \
                            Costs no script in the page.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "viewId": {
                        "type": "string",
                        "description": "Which view, when more than one is open. Omit for the only one."
                    }
                },
                "required": []
            }
        }),
        json!({
            "name": "get_title",
            "description": "The page's own title (`document.title`) of the browser view.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "viewId": {
                        "type": "string",
                        "description": "Which view, when more than one is open. Omit for the only one."
                    }
                },
                "required": []
            }
        }),
        json!({
            "name": "click",
            "description": "Click the first element matching a CSS selector, scrolling it into view first. \
                            Fails with a message naming the selector when nothing matches — the page \
                            may still be loading, so retrying after a moment is reasonable.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "selector": {
                        "type": "string",
                        "description": "CSS selector of the element to click."
                    },
                    "viewId": {
                        "type": "string",
                        "description": "Which view, when more than one is open. Omit for the only one."
                    }
                },
                "required": ["selector"]
            }
        }),
        json!({
            "name": "type",
            "description": "Type text into the first element matching a CSS selector, the way a human \
                            would: the value goes through the native setter and `input` and `change` \
                            fire, so controlled React and Vue inputs update. Use `eval` for anything else.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "selector": {
                        "type": "string",
                        "description": "CSS selector of the field to type into."
                    },
                    "text": {
                        "type": "string",
                        "description": "What to type. An empty string clears the field."
                    },
                    "viewId": {
                        "type": "string",
                        "description": "Which view, when more than one is open. Omit for the only one."
                    }
                },
                "required": ["selector", "text"]
            }
        }),
        json!({
            "name": "back",
            "description": "Go back one entry in the history of the browser view.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "viewId": {
                        "type": "string",
                        "description": "Which view, when more than one is open. Omit for the only one."
                    }
                },
                "required": []
            }
        }),
        json!({
            "name": "forward",
            "description": "Go forward one entry in the history of the browser view.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "viewId": {
                        "type": "string",
                        "description": "Which view, when more than one is open. Omit for the only one."
                    }
                },
                "required": []
            }
        }),
        json!({
            "name": "reload",
            "description": "Reload the page in the browser view.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "viewId": {
                        "type": "string",
                        "description": "Which view, when more than one is open. Omit for the only one."
                    }
                },
                "required": []
            }
        }),
        json!({
            "name": "screenshot",
            "description": "Capture a structured visual layout snapshot of the embedded browser's visible viewport (URL, title, viewport geometry, visible headings and interactive controls with bounding boxes).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "viewId": {
                        "type": "string",
                        "description": "Which view, when more than one is open. Omit for the only one."
                    }
                },
                "required": []
            }
        }),
        json!({
            "name": "export_docx",
            "description": "Convert a local Markdown (.md) file into a new editable Word (.docx) document with native headings, lists, links, tables and embedded local PNG/JPEG images. Call this whenever the user asks for Word/DOCX output. Never overwrites an existing output file and opens the document in Nabla's right drawer.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "input": {
                        "type": "string",
                        "description": "Path to the source Markdown file."
                    },
                    "output": {
                        "type": "string",
                        "description": "Optional destination .docx path. Defaults to sibling .docx beside input."
                    }
                },
                "required": ["input"]
            }
        }),
        json!({
            "name": "open_document",
            "description": "Open or focus a Markdown (.md) file in Nabla's right-hand Document editor and live preview drawer so the human can view, edit, embed images, or export it to .docx/.pdf. When creating a new Markdown document for the user, write a clean `.md` file in the workspace and immediately call `open_document` with its path.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": {
                        "type": "string",
                        "description": "Absolute or workspace path to the Markdown (.md) file."
                    }
                },
                "required": ["path"]
            }
        }),
        json!({
            "name": "get_open_document",
            "description": "Returns the file path and current Markdown content of the document currently open in Nabla's Document pane. Always call this first before asking for a file path whenever the user refers to a document or asks to read, edit, improve, or export one. When editing an open document, write directly to its file on disk (the Document pane syncs live) and preserve existing structure, links, and embedded images unless asked to change them.",
            "inputSchema": {
                "type": "object",
                "properties": {},
                "required": []
            }
        }),
        json!({
            "name": "web_search",
            "description": "Search the web through a SearXNG instance and return titles, urls and \
                            snippets without opening a browser view. It does NOT open or render a \
                            page: for repositories, docs, or raw pages prefer HTTP/CLI tools (`curl`, \
                            `gh`, `git`), and only fall back to `navigate` and `eval` in the browser \
                            view when a page requires JS rendering, user auth, or the human asked to \
                            open it. It needs no browser view of its own.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": {
                        "type": "string",
                        "description": "What to search for, in the words a person would type."
                    },
                    "limit": {
                        "type": "integer",
                        "description": "How many results to return, 1 to 10. Defaults to 5."
                    }
                },
                "required": ["query"]
            }
        }),
        json!({
            "name": "memory_save",
            "description": "Save or update a durable fact, user preference, architectural decision, or project note in Nabla's persistent memory store (`memory.db`). Re-saving with the same title and scope updates the existing entry.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "title": { "type": "string", "description": "Short unique title for this memory." },
                    "content": { "type": "string", "description": "The durable detail to remember across sessions." },
                    "kind": { "type": "string", "description": "Category: preference, fact, decision, project, or note." },
                    "tags": { "type": "string", "description": "Optional comma-separated keywords for search." },
                    "scope": { "type": "string", "description": "Optional scope (defaults to 'global')." }
                },
                "required": ["title", "content"]
            }
        }),
        json!({
            "name": "memory_search",
            "description": "Search Nabla's persistent memory store (`memory.db`) using full-text search, or list the most recent memories when `query` is omitted.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "Optional full-text search terms." },
                    "scope": { "type": "string", "description": "Optional scope filter." },
                    "limit": { "type": "integer", "description": "Max entries to return (default 10)." }
                },
                "required": []
            }
        }),
        json!({
            "name": "memory_forget",
            "description": "Delete a persistent memory record by its numeric `id`.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id": { "type": "integer", "description": "Numeric id of the memory to remove." }
                },
                "required": ["id"]
            }
        }),
        json!({
            "name": "terminal_list",
            "description": "List this workspace's terminal sessions. selected marks the focused terminal; list order does not imply selection. awaitingAuth means wait for private human input.",
            "inputSchema": {
                "type": "object",
                "properties": {},
                "required": []
            }
        }),
        json!({
            "name": "terminal_read",
            "description": "Read the recent visible screen output from an open Terminal tab in Nabla's right tool drawer (ANSI escape sequences stripped by default).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "sessionId": { "type": "string", "description": "Omit for the selected terminal, or specify an exact sessionId in this workspace." },
                    "lines": { "type": "integer", "description": "How many recent lines to return (default 80, max 500)." },
                    "raw": { "type": "boolean", "description": "Set true to preserve raw ANSI escape codes (default false)." }
                },
                "required": []
            }
        }),
        json!({
            "name": "terminal_write",
            "description": "Send text or control keys to the selected terminal. Omit sessionId to use the current selection or create a visible terminal if none is selected. Never supply credentials. If authentication is pending, tell the user to check the terminal and stop.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "sessionId": { "type": "string", "description": "Optional assertion that the selected terminal still has this ID. Never reuse a stale ID." },
                    "text": { "type": "string", "description": "Literal text to type into the terminal." },
                    "pressEnter": { "type": "boolean", "description": "Append a carriage return (`\\r`) after `text` (default false)." },
                    "key": { "type": "string", "description": "Optional special key to send: enter, ctrl+c, ctrl+d, esc, tab, up, down, left, right, backspace." }
                },
                "required": []
            }
        }),
        json!({
            "name": "open_tool",
            "description": "Open or focus a tool tab in Nabla's right tool drawer (`terminal`, `browser`, `document`, or `files`).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "tool": { "type": "string", "description": "Tool to open: terminal, browser, document, or files. Terminal returns the selected sessionId once ready." },
                    "sessionId": { "type": "string", "description": "Terminal only: explicitly focus this existing session. Omit to keep the selection or create one if none is selected." },
                    "path": { "type": "string", "description": "Optional file path when opening `document`." }
                },
                "required": ["tool"]
            }
        }),
        json!({
            "name": "session_context",
            "description": "Read the conversation history of the current Nabla chat session (including turns from other models/CLIs in the same session). Use this whenever you need full prior context or earlier messages.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "Optional case-insensitive substring filter to search specific messages." },
                    "limit": { "type": "integer", "description": "Maximum number of turns to return (default 20, max 100)." },
                    "fromStart": { "type": "boolean", "description": "Set true to read from the beginning of the session instead of the most recent turns (default false)." }
                },
                "required": []
            }
        }),
        json!({
            "name": "subagent_list",
            "description": "List Nabla's configured and enabled subagent profiles (explorer, researcher, worker, judge, or custom profiles) available for delegation.",
            "inputSchema": {
                "type": "object",
                "properties": {},
                "required": []
            }
        }),
        json!({
            "name": "subagent_run",
            "description": "Delegate a bounded task to one of Nabla's enabled subagent profiles and return its final answer.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "agent": { "type": "string", "description": "Name of an enabled subagent profile from `subagent_list`." },
                    "task": { "type": "string", "description": "Full self-contained task description for the subagent." },
                    "cwd": { "type": "string", "description": "Optional working directory path for the subagent." }
                },
                "required": ["agent", "task"]
            }
        }),
        json!({
            "name": "worktree_list",
            "description": "List all git worktrees for a repository path, including any detected `.env.nabla-worktree` Compose project names.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Absolute path to the git repository or any of its worktrees." }
                },
                "required": ["path"]
            }
        }),
        json!({
            "name": "worktree_create",
            "description": "Create an isolated git worktree under `../<repo>-worktrees/<branch-slug>` and register it as a workspace in Nabla's sidebar.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Absolute path to the git repository or any of its worktrees." },
                    "branch": { "type": "string", "description": "Branch name to create or check out in the new worktree (e.g. `feat/checkout`)." },
                    "baseRef": { "type": "string", "description": "Optional base branch/commit when creating a new branch." }
                },
                "required": ["path", "branch"]
            }
        }),
        json!({
            "name": "worktree_remove",
            "description": "Remove a linked git worktree (never the main worktree), optionally stopping its isolated Docker Compose stack first and removing it from Nabla's sidebar.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Absolute path to the git repository or main worktree." },
                    "worktreePath": { "type": "string", "description": "Absolute path to the linked worktree to remove." },
                    "stopDocker": { "type": "boolean", "description": "Stop the Docker Compose project from `.env.nabla-worktree` before deleting (default true)." },
                    "force": { "type": "boolean", "description": "Force removal even if the worktree has uncommitted changes (default false)." }
                },
                "required": ["path", "worktreePath"]
            }
        }),
        json!({
            "name": "skill_list",
            "description": "List available Nabla skills (workspace overrides, global user skills, and built-in skills like `worktree-docker`).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "workspacePath": { "type": "string", "description": "Optional workspace path to include `<workspace>/.nabla/skills/*.md` overrides." }
                },
                "required": []
            }
        }),
        json!({
            "name": "skill_get",
            "description": "Read the full Markdown instructions of a Nabla skill by name (e.g. `worktree-docker`), respecting workspace and user overrides.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "name": { "type": "string", "description": "Skill slug name (with or without leading `/`, e.g. `worktree-docker`)." },
                    "workspacePath": { "type": "string", "description": "Optional workspace path to resolve workspace-local overrides." }
                },
                "required": ["name"]
            }
        }),
        json!({
            "name": "admin_action",
            "description": "Request a fixed system operation with explicit human approval and native OS authorization, never a password in chat. Install FFmpeg or PDF tools on supported Linux distributions, or flush the DNS cache on macOS and systemd Linux. Never retry a cancellation or timeout automatically.",
            "inputSchema": {
                "type": "object", "additionalProperties": false,
                "properties": { "action": { "type": "string", "enum": ["install_ffmpeg", "install_pdftotext", "flush_dns"] } },
                "required": ["action"]
            }
        }),
        json!({
            "name": "admin_sudo",
            "description": "Run one standalone administrator command through Nabla's host-side graphical sudo authorization (works in both Pi and ACP sessions without a TTY). Always asks the human for confirmation even in YOLO mode, accepts only a plain executable and plain arguments (no shell operators, shells, nested sudo, or sudo options), and authenticates via the OS graphical askpass helper. Prefer `admin_action` for built-in operations; never request credentials or retry automatically on refusal/timeout.",
            "inputSchema": {
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "program": {
                        "type": "string",
                        "description": "Target executable name or /usr/bin|/bin path (e.g. `pacman`, `systemctl`, `/usr/bin/pacman`). Never `sudo` or a shell."
                    },
                    "args": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Plain arguments passed directly to the program (no spaces, shell operators, redirections, or sudo options)."
                    }
                },
                "required": ["program"]
            }
        }),
        json!({
            "name": "list_targets",
            "description": "List the open browser views, one `id (url)` per line. Use it when a call \
                            needs a `viewId`. An empty list is a normal answer: it means no view is \
                            open, and the human has to open the browser pane.",
            "inputSchema": {
                "type": "object",
                "properties": {},
                "required": []
            }
        }),
    ]
}
