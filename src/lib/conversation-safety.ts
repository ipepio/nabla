// Common filters for user-reviewable extracts (Task proposals and clean forks).
// Best effort, not a substitute for human review before sending text elsewhere.
const SECRET_RULES: ReadonlyArray<[RegExp, string]> = [
  [/-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----[\s\S]*?(?:-----END [A-Z0-9 ]*PRIVATE KEY-----|$)/g, "[REDACTED]"],
  [/\b(?:sk-(?:proj-|ant-|live-|test-)?[A-Za-z0-9_-]{12,}|pk_(?:live|test)_[A-Za-z0-9]{12,}|gh[pousr]_[A-Za-z0-9_]{16,}|github_pat_[A-Za-z0-9_]{20,}|xox[baprs]-[A-Za-z0-9-]{10,}|AIza[0-9A-Za-z_-]{20,}|AKIA[0-9A-Z]{16})\b/g, "[REDACTED]"],
  [/\beyJ[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}\b/g, "[REDACTED]"],
  [/(\b(?:Authorization\s*:\s*)?(?:Bearer|Basic)\s+)((?!\[REDACTED\])[A-Za-z0-9._~+/=-]{8,})/gi, "$1[REDACTED]"],
  [/(\bhttps?:\/\/)([^:@\s/]+):([^@\s/]+)@/gi, "$1[REDACTED]@"],
  // Include quoted JSON keys, spaces in quoted values and incomplete lines.
  [/(\b[A-Z0-9_]*(?:api[_-]?key|secret|token|password|passwd|pwd|private[_-]?key|access[_-]?key|client[_-]?secret|auth[_-]?token|cookie)\b["']?\s*[:=]\s*)(?:"(?:\\.|[^"\\\r\n])*(?:"|$)|'(?:\\.|[^'\\\r\n])*(?:'|$)|[^\s"',;}{]+)/gim, "$1[REDACTED]"],
];

const HIDDEN_BLOCK_RE =
  /<(thinking|think|reasoning|system|system-reminder|tool_call|tool_use|tool_result|approval|permission)\b[^>]*>[\s\S]*?(?:<\/\1>|$)/gi;
const CONTROL_LINE_RE =
  /^\s*(?:\[(?:system|tool|thinking|reasoning|approval|permission|request)\]|(?:system|tool|thinking|approval|permission)\s*:)/i;
const APPROVAL_JSON_RE = /"(?:extension_ui_request|requestId|confirmed)"\s*:/i;
const APPROVAL_ONLY_RE =
  /^(?:approve[ds]?|allow(?:\s+once|\s+this|\s+always)?|always\s+allow|permit(?:ir)?(?:\s+una\s+vez|\s+siempre)?|confirm(?:ed|ado)?|den(?:y|ied)(?:\s+once|\s+always)?|denegado|cancel(?:led|ed|ado)?|grant(?:ed)?|permission\s+granted|ok(?:ay)?(?:,?\s*(?:run|proceed|go\s+ahead|do\s+it|allow))?|yes(?:,?\s*(?:run|proceed|go\s+ahead|allow|approve|confirm))?|s[ií](?:,?\s*(?:ejecuta|contin[uú]a|permite|aprueba|confirma))?|go\s+ahead|proceed|adelante)[.!?\s]*$/i;

export function redactSecrets(text: string): { text: string; redacted: boolean } {
  let out = text;
  for (const [pattern, replacement] of SECRET_RULES) out = out.replace(pattern, replacement);
  return { text: out, redacted: out !== text };
}

export function sanitizeConversationText(raw: string): { text: string; redacted: boolean } {
  const filtered = raw
    .replace(HIDDEN_BLOCK_RE, "")
    .split(/\r?\n/)
    .filter((line) => !CONTROL_LINE_RE.test(line))
    .join("\n")
    .replace(/\n{3,}/g, "\n\n")
    .trim();
  return redactSecrets(filtered);
}

export function isApprovalOrControlMessage(text: string): boolean {
  const trimmed = text.trim();
  return trimmed === "" || APPROVAL_JSON_RE.test(trimmed) || APPROVAL_ONLY_RE.test(trimmed);
}
