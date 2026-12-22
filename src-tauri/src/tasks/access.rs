//! A reviewed ceiling, not a change to the profile permission chip. Pi's hook
//! intersects this snapshot with the live profile on every tool call.
use super::model::{Draft, Mode};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AccessMode {
    Read,
    Write,
    Yolo,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Approval {
    Block,
    Ask,
    Always,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TaskAccess {
    pub mode: AccessMode,
    pub approval: Approval,
    pub mcp_tools: Vec<String>,
}

impl TaskAccess {
    pub fn validate(&self) -> Result<(), String> {
        if self.mcp_tools.len() > 24 || self.mcp_tools.iter().any(|name| !valid_mcp(name)) {
            return Err("Choose exact MCP tool names. Shared desktop and administrative tools are not available to Tasks.".into());
        }
        if self.mode == AccessMode::Read && self.mcp_tools.iter().any(|n| !public_search(n)) {
            return Err("Read-only tasks support only the Nabla web search MCP tool".into());
        }
        Ok(())
    }

    pub fn tools(&self, questions: bool) -> String {
        let mut tools = vec!["read", "ls", "find", "grep"];
        if self.mode != AccessMode::Read {
            tools.extend(["write", "edit", "bash"]);
        }
        if questions {
            tools.extend(["ask_select", "ask_input", "ask_confirm"]);
        }
        tools.extend(self.mcp_tools.iter().map(String::as_str));
        tools.join(",")
    }
}

fn public_search(name: &str) -> bool {
    name == "mcp__nabla_browser__web_search"
}

fn valid_mcp(name: &str) -> bool {
    if name.len() > 160 || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
        return false;
    }
    let Some((server, tool)) = name.strip_prefix("mcp__").and_then(|n| n.split_once("__")) else {
        return false;
    };
    !server.is_empty() && !tool.is_empty() && (server != "nabla_browser" || public_search(name))
}

impl Draft {
    pub fn can_write(&self) -> bool {
        self.access
            .as_ref()
            .is_some_and(|a| a.mode != AccessMode::Read)
    }

    pub fn can_confirm(&self) -> bool {
        self.access
            .as_ref()
            .is_some_and(|a| a.approval != Approval::Block)
    }

    pub fn can_attach(&self) -> bool {
        self.mode != Mode::Autonomous || self.can_confirm()
    }

    pub fn participation(&self) -> String {
        let mut description = match &self.access {
            None => {
                "Only use the supplied context. Do not claim to have used tools or written files."
                    .to_owned()
            }
            Some(access) => format!(
                "Use only the enabled tools in this workspace: {}. Respect the live Nabla permission hook. If permission is denied do not retry or use another tool to bypass it.",
                access.tools(self.mode != Mode::Autonomous)
            ),
        };
        if self.mode == Mode::Autonomous {
            description.push_str(" No conversational input is available. The permission hook alone handles approvals.");
        } else {
            description.push_str(" Use an ask tool for required input.");
        }
        description
    }
}

/// Pi can start despite an extension load error. No prompt may reach a
/// tool-capable child until its task-only hook reports successful registration.
pub(super) fn verify_gate(
    runtime: &crate::process::ProcessManager,
    key: &str,
) -> Result<(), String> {
    let reply = runtime
        .send(key, "get_commands", serde_json::Map::new())
        .map_err(|e| e.to_string())?;
    if reply.success
        && reply
            .data
            .as_ref()
            .and_then(|d| d["commands"].as_array())
            .is_some_and(|commands| {
                commands
                    .iter()
                    .any(|cmd| cmd["name"] == "nabla-task-gate" && cmd["source"] == "extension")
            })
    {
        return Ok(());
    }
    Err("Task permission hook did not load. No prompt was sent.".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capability_names_cannot_widen_the_tool_list() {
        for name in [
            "bash",
            "mcp__a__*",
            "mcp__a__read,bash",
            "mcp__nabla_browser__eval",
            "mcp__nabla_browser__admin_action",
            "mcp__nabla_browser__terminal_write",
        ] {
            assert!(!valid_mcp(name));
        }
        let mut access = TaskAccess {
            mode: AccessMode::Read,
            approval: Approval::Block,
            mcp_tools: vec!["mcp__nabla_browser__web_search".into()],
        };
        assert!(access.validate().is_ok());
        assert_eq!(
            access.tools(false),
            "read,ls,find,grep,mcp__nabla_browser__web_search"
        );
        access.mcp_tools.push("mcp__demo__list".into());
        assert!(access.validate().is_err());
        access.mode = AccessMode::Write;
        assert!(access.validate().is_ok());
        assert!(access.tools(false).contains("write,edit,bash"));
        assert!(!access.tools(false).contains("ask_"));
    }
}
