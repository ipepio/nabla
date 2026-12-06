import { test } from 'node:test';
import { deepStrictEqual, equal, ok } from 'node:assert/strict';
import { artifactPaths } from '../src/components/chat/artifact-paths.ts';

const ROOT = '/work/demo';

function rel(text: string, root: string = ROOT): string[] {
  return artifactPaths(text, root);
}

function assertSafeResults(result: string[]): void {
  ok(Array.isArray(result), 'artifactPaths must return an array');
  const seen = new Set<string>();
  for (const entry of result) {
    ok(typeof entry === 'string' && entry.length > 0, 'entries must be non-empty strings');
    ok(!entry.startsWith('/'), 'expected a relative path, got ' + entry);
    ok(!entry.split('/').includes('..'), 'expected no traversal, got ' + entry);
    ok(!/^[a-z][a-z0-9+.-]*:/i.test(entry), 'expected no URL scheme, got ' + entry);
    ok(!seen.has(entry), 'duplicate entry ' + entry);
    seen.add(entry);
  }
}

test('extracts a bare relative raster path', () => {
  const result = rel('Saved the chart at ./plots/chart.png');
  deepStrictEqual(result, ['plots/chart.png']);
  assertSafeResults(result);
});

test('extracts several relative paths in document order', () => {
  const result = rel('Files: ./plots/chart.png then ./reports/summary.pdf');
  deepStrictEqual(result, ['plots/chart.png', 'reports/summary.pdf']);
});

test('maps a workspace-absolute pdf path onto the workspace', () => {
  deepStrictEqual(rel('Saved to /work/demo/reports/a.pdf'), ['reports/a.pdf']);
});

test('accepts a workspace root with a trailing slash', () => {
  deepStrictEqual(rel('/work/demo/reports/a.pdf', '/work/demo/'), ['reports/a.pdf']);
});

test('ignores sibling directories that share the workspace prefix', () => {
  deepStrictEqual(rel('Outside: /work/demoX/reports/a.pdf and /work/demo-extra/plots/chart.png'), []);
});

test('ignores the workspace root itself', () => {
  deepStrictEqual(rel('The workspace root is /work/demo and nothing else'), []);
});

test('rejects parent-directory escapes', () => {
  deepStrictEqual(rel('Escapes: ../secret.png ./../secret.png /work/demo/../outside.png'), []);
});

test('rejects any path containing a .. segment', () => {
  deepStrictEqual(rel('./plots/../chart.png and ./a/../../b.png'), []);
});

test('ignores http and https URLs', () => {
  deepStrictEqual(rel('https://example.com/plots/chart.png http://cdn.test/reports/a.pdf'), []);
});

test('still extracts local paths next to URLs', () => {
  const result = rel('Local copy at ./plots/chart.png and mirror at https://example.com/plots/chart.png');
  deepStrictEqual(result, ['plots/chart.png']);
});

test('ignores file: URLs', () => {
  deepStrictEqual(rel('file:///work/demo/reports/a.pdf'), []);
  deepStrictEqual(rel('file://localhost/work/demo/reports/a.pdf'), []);
});

test('ignores paths inside fenced code blocks', () => {
  const text = ['Render it like this:', '', '```', './plots/chart.png', '```', '', 'Then open ./reports/summary.pdf'].join('\n');
  deepStrictEqual(rel(text), ['reports/summary.pdf']);
});

test('ignores paths inside an unclosed fenced code block', () => {
  const text = ['```', './plots/chart.png', './reports/a.pdf'].join('\n');
  deepStrictEqual(rel(text), []);
  deepStrictEqual(rel('```python\n./plots/chart.png'), []);
});

test('extracts markdown links and images', () => {
  const result = rel('See [the chart](./plots/chart.png) and ![diagram](./img/diagram.png).');
  deepStrictEqual(result, ['plots/chart.png', 'img/diagram.png']);
  assertSafeResults(result);
});

test('extracts a workspace-absolute path from a markdown link', () => {
  deepStrictEqual(rel('[the report](/work/demo/reports/a.pdf)'), ['reports/a.pdf']);
});

test('deduplicates repeated paths', () => {
  deepStrictEqual(rel('./plots/chart.png\n./plots/chart.png\n![same](./plots/chart.png)'), ['plots/chart.png']);
});

test('deduplicates relative and workspace-absolute spellings of one file', () => {
  deepStrictEqual(rel('./plots/chart.png and /work/demo/plots/chart.png'), ['plots/chart.png']);
});

test('ignores unsupported file formats', () => {
  deepStrictEqual(rel('./notes.txt ./data.csv ./clip.mp4 ./archive.zip ./model.pkl'), []);
});

test('accepts png, jpg, jpeg and pdf artifacts', () => {
  deepStrictEqual(rel('./a.png ./b.jpg ./c.jpeg ./d.pdf'), ['a.png', 'b.jpg', 'c.jpeg', 'd.pdf']);
});
test('returns an empty list when there is nothing to extract', () => {
  deepStrictEqual(rel('Just prose, no files at all'), []);
  deepStrictEqual(rel(''), []);
});

test('requires a workspace root to relativize absolute paths', () => {
  deepStrictEqual(artifactPaths('Saved to /work/demo/reports/a.pdf', ''), []);
  deepStrictEqual(rel('./plots/chart.png', ''), ['plots/chart.png']);
});

test('keeps results relative, unique and bounded under load', () => {
  const lines: string[] = [];
  for (let i = 0; i < 400; i += 1) {
    lines.push('./plots/p' + i + '.png');
  }
  const result = rel(lines.join('\n') + '\n/work/demo/reports/a.pdf');
  assertSafeResults(result);
  ok(result.length > 0, 'expected at least one artifact');
  ok(result.length <= 401, 'expected a bounded result set');
  equal(result[0], 'plots/p0.png');
});

// ── inline code spans (S4) ───────────────────────────────────────────────────
// The most common way an agent cites what it wrote is inside backticks, so a span
// is read like any other mention and the backticks never reach the path.

test('extracts a relative path from an inline code span', () => {
  deepStrictEqual(rel('Saved to `./plots/chart.png` and nothing else.'), ['plots/chart.png']);
});

test('extracts a workspace-absolute path from an inline code span', () => {
  deepStrictEqual(rel('Written to `/work/demo/reports/a.pdf`'), ['reports/a.pdf']);
});

test('an inline code span keeps the path whole when it holds a space', () => {
  deepStrictEqual(rel('Saved to `./plots/my chart.png`'), ['plots/my chart.png']);
});

test('does not report the same file twice when it is both bare and backticked', () => {
  deepStrictEqual(rel('`./plots/chart.png` and ./plots/chart.png'), ['plots/chart.png']);
});

// ── fenced code blocks ───────────────────────────────────────────────────────

test('a backtick fence is not closed by a tilde run', () => {
  const text = ['```', './plots/chart.png', '~~~', './reports/a.pdf', '```', 'Then ./img/real.png'].join('\n');
  deepStrictEqual(rel(text), ['img/real.png']);
});

test('a tilde fence is not closed by a backtick run', () => {
  const text = ['~~~', './plots/chart.png', '```', './reports/a.pdf', '~~~', 'Then ./img/real.png'].join('\n');
  deepStrictEqual(rel(text), ['img/real.png']);
});

test('a fence opened with a language swallows the block', () => {
  const text = ['```mermaid', 'graph TD;', './plots/chart.png', '```', './img/real.png'].join('\n');
  deepStrictEqual(rel(text), ['img/real.png']);
});

test('a fence opened and closed on one line does not devour what follows', () => {
  const text = 'Run ```code``` then open ./plots/chart.png';
  deepStrictEqual(rel(text), ['plots/chart.png']);
});

test('an indented fence still hides its content', () => {
  const text = ['  ```sh', '  ./plots/chart.png', '  ```', './img/real.png'].join('\n');
  deepStrictEqual(rel(text), ['img/real.png']);
});

// ── document order ───────────────────────────────────────────────────────────

test('keeps the order of the prose, mixing links and bare paths', () => {
  const text = 'First ./a.png then [b](./b.png) and finally `./c.pdf`';
  deepStrictEqual(rel(text), ['a.png', 'b.png', 'c.pdf']);
});

test('keeps the order when a link comes first', () => {
  const text = '[chart](./plots/a.png) and later ./plots/b.png';
  deepStrictEqual(rel(text), ['plots/a.png', 'plots/b.png']);
});

// ── decoding ─────────────────────────────────────────────────────────────────

test('decodes percent escapes once and returns the decoded relative path', () => {
  deepStrictEqual(rel('Saved to ./plots/my%20chart.png'), ['plots/my chart.png']);
});

test('a malformed percent escape is refused, not guessed', () => {
  deepStrictEqual(rel('./plots/%E0%A4%A.png'), []);
});

test('a percent-encoded parent segment is refused after decoding', () => {
  deepStrictEqual(rel('./plots/%2E%2E/secret.png'), []);
});

// ── dotfiles are judged on the relative path ─────────────────────────────────

test('accepts a workspace that itself lives under a dotted directory', () => {
  const root = '/Users/me/.config/demo';
  deepStrictEqual(artifactPaths('/Users/me/.config/demo/plots/a.png', root), ['plots/a.png']);
});

test('rejects a dotfile directory inside the workspace', () => {
  deepStrictEqual(rel('./.hidden/a.png'), []);
  deepStrictEqual(rel('/work/demo/.env/a.png'), []);
});

// ── markdown link shapes ─────────────────────────────────────────────────────

test('drops the optional markdown title', () => {
  deepStrictEqual(rel('[chart](./plots/a.png "My chart")'), ['plots/a.png']);
  deepStrictEqual(rel("[chart](./plots/a.png 'My chart')"), ['plots/a.png']);
});

test('drops the angle brackets of an escaped link target', () => {
  deepStrictEqual(rel('[chart](<./plots/a.png>)'), ['plots/a.png']);
});

test('trims quotes and trailing punctuation around a bare path', () => {
  deepStrictEqual(rel('See "./plots/a.png", or (./plots/b.png).'), ['plots/a.png', 'plots/b.png']);
});

// ── deduplication ────────────────────────────────────────────────────────────

test('deduplicates preserving the first occurrence', () => {
  const text = '[b](./b.png) then ./a.png then [a again](./a.png)';
  deepStrictEqual(rel(text), ['b.png', 'a.png']);
});

// ── the extension whitelist ──────────────────────────────────────────────────

test('accepts every previewable image format plus pdf', () => {
  deepStrictEqual(rel('./a.png ./b.jpg ./c.jpeg ./d.gif ./e.webp ./f.pdf'), [
    'a.png',
    'b.jpg',
    'c.jpeg',
    'd.gif',
    'e.webp',
    'f.pdf',
  ]);
});

test('rejects svg and every format the chat does not preview', () => {
  deepStrictEqual(rel('./a.svg ./b.txt ./c.csv ./d.mp4 ./e.zip ./f.html ./g.pkl'), []);
});

// ── refusals ─────────────────────────────────────────────────────────────────

test('rejects backslashes, schemes, traversal and control characters', () => {
  deepStrictEqual(rel('./plots\\chart.png'), []);
  deepStrictEqual(rel('C:\\work\\demo\\a.png'), []);
  deepStrictEqual(rel('../a.png ./../b.png'), []);
  deepStrictEqual(rel('file:///work/demo/a.png'), []);
  deepStrictEqual(rel('./plots/a\u0000.png'), []);
});

test('a bare fence run inside a sentence is text, not a fence', () => {
  // A model explaining Markdown writes this literally; treating the run as an
  // opening fence would swallow the rest of the answer.
  deepStrictEqual(rel('usa ``` para código ./plots/a.png'), ['plots/a.png']);
});

test('a bare tilde run inside a sentence is text too', () => {
  deepStrictEqual(rel('usa ~~~ para código ./plots/a.png y ./b.png'), ['plots/a.png', 'b.png']);
});

test('an unclosed fence at the start of a line still swallows the rest', () => {
  deepStrictEqual(rel('```sh\n./plots/a.png\n./reports/b.pdf'), []);
});
