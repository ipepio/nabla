/**
 * Mermaid preview policy – zero-dependency, security-first.
 *
 * Accepts only closed flowchart / sequence-diagram sources that contain
 * no HTML, external resources, click handlers, image nodes, URL schemes,
 * or configuration directives.
 */

const MAX_SOURCE_LENGTH = 10_000;

/** Recognised diagram-type keywords (first non-empty line). */
const ALLOWED_DIAGRAM_TYPES: ReadonlySet<string> = new Set([
  'graph',
  'flowchart',
  'sequencediagram',
]);

/** Patterns whose presence anywhere in the source is an instant reject. */
const FORBIDDEN_PATTERNS: readonly RegExp[] = [
  // HTML / XML tags
  /<\/?[a-zA-Z][^>]*>/,

  // %%{ … }%% directive blocks (init, config, etc.)
  /%%\{/, 

  // Frontmatter delimiters at start of source
  /^---/,

  // click keyword (event bindings)
  /\bclick\b/i,

  // Image / media node shapes
  /@[{(:]/,

  // URL schemes
  /https?:\/\//i,
  /ftp:\/\//i,
  /data:/i,
  /javascript:/i,
  /file:\/\//i,

  // External resource loading
  /\b(?:link|include|import)\s+(?:https?|url)/i,

  // Configuration overrides
  /%%(?!$).*?(?:config|init|global|secure|theme)/i,
];

/**
 * Returns `true` when the given code block can be safely rendered as a
 * Mermaid diagram preview.
 *
 * @param language   - fence language tag (must be exactly `"mermaid"`)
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

  // Language gate
  if (language !== 'mermaid') return false;

  // Block must be closed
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

  // Diagram type must be recognised
  const firstLine = trimmed.split('\n')[0].trim().toLowerCase();
  const diagramType = firstLine.replace(/[;\s].*$/, '');
  if (!ALLOWED_DIAGRAM_TYPES.has(diagramType)) return false;

  return true;
}
