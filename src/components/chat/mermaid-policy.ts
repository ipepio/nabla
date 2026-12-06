/**
 * Mermaid preview policy — zero-dependency, security-first (S5 of
 * `odd/tasks/chat-artifact-previews.md`).
 *
 * The chat renders a Mermaid fence as an image, which means the diagram source
 * the model wrote reaches a renderer. This module is the gate that decides whether
 * it may: only a CLOSED block whose first line declares a flowchart or a sequence
 * diagram, and only when the source carries none of the shapes that would make
 * Mermaid fetch something, run something, or read something.
 *
 * THREE DEFENCES, and this is the first: the curated deny list below (nothing
 * here is a syntax check, so it must not pretend to be one), then Mermaid itself
 * configured with `securityLevel: "strict"` and `htmlLabels: false`, and finally
 * the result painted as an `<img>` from an SVG blob — a document in an `<img>`
 * cannot run script, whatever it contains.
 *
 * The deny list is deliberately about SHAPES, not about words. A pattern that
 * rejects a substring wherever it appears also rejects legitimate diagrams: `A`
 * labelled "Click here" is not a click directive, `data: 42%` is not a data URI,
 * and `Result<T, E>` in a node label is not HTML. Each pattern below therefore
 * anchors itself to the position or the syntax that actually carries the risk.
 */

const MAX_SOURCE_LENGTH = 10_000;

/** Recognised diagram-type keywords (the first line that is not a comment). */
const ALLOWED_DIAGRAM_TYPES: ReadonlySet<string> = new Set([
  'graph',
  'flowchart',
  'sequencediagram',
]);

/**
 * Tags that can load, embed or script something. The list is curated instead of
 * "any `<tag>`": generic angle brackets are how a label writes a type
 * (`Result<T, E>`, `Promise<string>`), and rejecting those would reject the
 * diagrams people actually draw about code.
 */
const DANGEROUS_TAGS =
  /<\/?(?:script|iframe|object|embed|svg|img|image|use|a|style|link|meta|base|form|input|video|audio|track|foreignObject)\b[^>]*>/i;

/**
 * Inline event handlers (`onerror=`, `onclick=`, …). They are the payload an
 * otherwise harmless tag carries, so they are refused on their own.
 */
const EVENT_HANDLER = /\bon[a-z]+\s*=/i;

/** Patterns whose presence anywhere in the source is an instant reject. */
const FORBIDDEN_PATTERNS: readonly RegExp[] = [
  // HTML / SVG that can load or run something, and the handlers that ride on it.
  DANGEROUS_TAGS,
  EVENT_HANDLER,

  // %%{ … }%% directive blocks (init, config, theme, …). Ordinary comments
  // (`%% tema oscuro`) are prose and pass.
  /%%\{/,

  // Frontmatter. `\s*` rather than `^---` so a leading blank line cannot smuggle
  // it past the gate.
  /^\s*---/,

  // The `click` directive, only where a directive can start a line
  // (`click A call fn`). A label such as `A[Click here]` is not one.
  /^\s*click\b/im,

  // Image / ER node shapes (`@{ img: … }`, `A@{ shape: … }`), a conservative deny:
  // the shapes themselves are harmless, but they are the only syntax that can name
  // an external resource, and no diagram in this chat needs them.
  /@[{(:]/,

  // URL schemes. `data:` only in its URI form (`data:image/svg+xml;base64,…`), so
  // a label that reads `data: 42%` is allowed.
  /https?:\/\//i,
  /ftp:\/\//i,
  /data:[a-z0-9.+-]+\//i,
  /javascript:/i,
  /file:\/\//i,

  // External resource loading.
  /\b(?:link|include|import)\s+(?:https?|url)/i,
];

/**
 * Returns `true` when the given code block can be safely rendered as a
 * Mermaid diagram preview.
 *
 * @param language   - fence language tag (`mermaid`, case-insensitive)
 * @param source     - raw diagram text
 * @param isClosed   - whether the fenced code block is properly closed
 * @param isEnabled  - whether the mermaid-preview feature flag is on
 */
export function canPreviewMermaid(
  language: string,
  source: string,
  isClosed: boolean,
  isEnabled: boolean,
): boolean {
  // Feature gate
  if (!isEnabled) return false;

  // Language gate, case-insensitive: people write ```Mermaid.
  if (language.trim().toLowerCase() !== 'mermaid') return false;

  // Block must be closed: half a diagram is a diagram that changes as it streams.
  if (!isClosed) return false;

  // Non-blank source
  const trimmed = source.trim();
  if (trimmed.length === 0) return false;

  // Length cap
  if (source.length > MAX_SOURCE_LENGTH) return false;

  // Forbidden patterns
  for (const pattern of FORBIDDEN_PATTERNS) {
    if (pattern.test(source)) return false;
  }

  // Diagram type must be recognised. Mermaid allows comments and blank lines
  // above the declaration, so the first line that is neither is the one that
  // names the diagram (`%% tema oscuro` is prose, not a directive).
  const declaration = trimmed
    .split('\n')
    .map((line) => line.trim())
    .find((line) => line !== '' && !line.startsWith('%%'));
  if (declaration === undefined) return false;
  const diagramType = declaration.toLowerCase().replace(/[;\s].*$/, '');
  if (!ALLOWED_DIAGRAM_TYPES.has(diagramType)) return false;

  return true;
}
