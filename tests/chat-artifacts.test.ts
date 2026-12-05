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
