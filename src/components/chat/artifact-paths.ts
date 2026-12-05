const ALLOWED_EXT = new Set(['.png', '.jpg', '.jpeg', '.pdf']);
const MAX_INPUT = 100_000;
const MAX_RESULTS = 500;

function normalizeRoot(root: string): string {
  if (!root) return '';
  let r = root.replace(/\\/g, '/');
  while (r.length > 1 && r.endsWith('/')) r = r.slice(0, -1);
  return r;
}

function stripFences(text: string): string {
  const lines = text.split('\n');
  const out: string[] = [];
  let inFence = false;
  for (const line of lines) {
    const t = line.trimStart();
    if (t.startsWith('```') || t.startsWith('~~~')) {
      inFence = !inFence;
      continue;
    }
    if (!inFence) out.push(line);
  }
  return out.join('\n');
}

function stripCodeSpans(text: string): string {
  return text.replace(/`[^`]+`/g, '');
}

function hasDotSegment(p: string): boolean {
  return p.split('/').some(s => s === '..');
}

function hasControlChars(s: string): boolean {
  for (let i = 0; i < s.length; i++) {
    const c = s.charCodeAt(i);
    if (c < 32 && c !== 9) return true;
    if (c === 127) return true;
  }
  return false;
}

function isUnsafePath(raw: string): boolean {
  if (raw.includes('\\')) return true;
  if (hasControlChars(raw)) return true;
  try { raw = decodeURIComponent(raw); } catch { /* keep original */ }
  if (raw.includes('\\')) return true;
  if (hasControlChars(raw)) return true;
  if (/^[a-zA-Z][a-zA-Z0-9+.-]*:/.test(raw)) return true;
  if (raw.startsWith('//')) return true;
  if (hasDotSegment(raw)) return true;
  // Reject dotfiles: any segment starting with '.'
  if (raw.split('/').some((s, i) => s.startsWith('.') && !(i === 0 && s === '.'))) return true;
  return false;
}

function getExtension(path: string): string {
  const base = path.split('/').pop() ?? '';
  const dot = base.lastIndexOf('.');
  return dot >= 0 ? base.slice(dot).toLowerCase() : '';
}

function extractMarkdownLinks(text: string): string[] {
  const results: string[] = [];
  const re = /!?\[[^\]]*\]\(([^)]+)\)/g;
  let m: RegExpExecArray | null;
  while ((m = re.exec(text)) !== null) {
    results.push(m[1]);
  }
  return results;
}

function extractBarePaths(text: string): string[] {
  const results: string[] = [];
  // Match complete tokens only: ./ or / must appear at start-of-string or
  // after a non-path character (not word chars, dots, slashes, etc.)
  const re = /(?:^|(?<=[^a-zA-Z0-9._\/]))(\.\/|\/)\S*/g;
  let m: RegExpExecArray | null;
  while ((m = re.exec(text)) !== null) {
    let p = m[0];
    while (p.length > 0 && '.,;:!?)]}'.includes(p[p.length - 1])) {
      p = p.slice(0, -1);
    }
    if (p.length > 0) results.push(p);
  }
  return results;
}

export function artifactPaths(text: string, root: string): string[] {
  if (!text || text.length > MAX_INPUT) return [];

  const normRoot = normalizeRoot(root);
  let processed = stripFences(text);
  processed = stripCodeSpans(processed);

  const candidates = [
    ...extractMarkdownLinks(processed),
    ...extractBarePaths(processed),
  ];

  const seen = new Set<string>();
  const results: string[] = [];

  for (const candidate of candidates) {
    if (results.length >= MAX_RESULTS) break;
    if (isUnsafePath(candidate)) continue;

    let relPath: string;
    if (candidate.startsWith('./')) {
      relPath = candidate.slice(2);
    } else if (candidate.startsWith('/') && normRoot) {
      if (!candidate.startsWith(normRoot + '/')) continue;
      relPath = candidate.slice(normRoot.length + 1);
    } else {
      continue;
    }

    if (!relPath || relPath.length === 0) continue;
    if (hasDotSegment(relPath)) continue;
    if (!ALLOWED_EXT.has(getExtension(relPath))) continue;
    if (seen.has(relPath)) continue;

    seen.add(relPath);
    results.push(relPath);
  }

  return results;
}
