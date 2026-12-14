// Equivalence of the incremental artifact parser (`createArtifactPathCache` in
// `src/components/chat/artifact-paths.ts`) with the full parser.
//
// The full `artifactPaths(text, root)` is the contract: every prefix, every
// chunk split and every rewrite of a streamed answer must produce exactly the
// same list, including the safety refusals, fence transitions, cross-line
// links, deduplication and result limits. The cache may only change how much
// text is re-read on an append-only delta.
import { test } from 'node:test';
import { deepStrictEqual, equal, ok } from 'node:assert/strict';
import {
  artifactPaths,
  createArtifactPathCache,
} from '../src/components/chat/artifact-paths.ts';

const ROOT = '/work/demo';

const FIXTURES = [
  '',
  'Plain prose with no paths at all',
  'Saved the chart at ./plots/chart.png then ./reports/summary.pdf',
  'Mixed ./a.png, [b](./b.png), `./c.pdf` and ![d](./img/d.png).',
  'Saved to `./plots/my chart.png` and ./plots/my%20chart.png',
  'Escapes: ../secret.png ./plots/../x.png ./a\\b.png /work/demo/../x.png',
  'Workspace root: /work/demo/reports/a.pdf and /work/demoX/plots/b.png',
  'URLs https://example.com/a.png file:///work/demo/a.pdf ./local.png',
  'Dotfiles: ./a/.hidden/x.png ./ .png ./ok.png',
  'Render it like this:\n```sh\n./plots/in-fence.png\n```\nThen ./plots/out.png',
  '~~~ts\n./plots/tilde.png\n```\n./not-closed.png\n~~~\n./plots/after.png',
  '```\n./plots/unclosed.png\n./more.png',
  'Run ```code``` then open ./plots/a.png',
  'usa ``` para código ./plots/a.png',
  'Intro\n  ```mermaid\ngraph TD;\n./plots/mermaid.png\n  ```\n./plots/tail.pdf\n',
  'First line\n[the chart\nstill alt](./plots/linked.png "title")\n./plots/bare.png',
  'Broken bracket [ here\n[already closed] text\n./plots/a.png\nanother ](\n./plots/b.png)\n',
  'Complete [a](b [c) ./plots/a.png and [d](./plots/d.png)',
  'Nested [a [b]](./plots/x.png) then ./plots/y.png',
  'A link opened early [pending\nand closed later](./plots/late.png)\n./plots/z.png',
  '[angle](<./plots/space name.png>) and [empty]() then ./a.png',
  'Duplicate ./a.png\n./a.png\n![a](./a.png)\n/work/demo/a.png',
  'Percent ./plots/%E0%A4%A.png ./plots/%2E%2E/x.png ./plots/a%20b.png',
];

/** Deterministic PRNG, so a failing stream can be reproduced from the seed. */
function pseudoRandom(seed: number): () => number {
  let state = seed >>> 0;
  return () => {
    state = (state + 0x6d2b79f5) >>> 0;
    let t = state;
    t = Math.imul(t ^ (t >>> 15), t | 1);
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

test('every prefix of every fixture matches the full parser', () => {
  for (const fixture of FIXTURES) {
    const cache = createArtifactPathCache();
    for (let end = 0; end <= fixture.length; end += 1) {
      const prefix = fixture.slice(0, end);
      deepStrictEqual(
        cache.pathsFor(prefix, ROOT),
        artifactPaths(prefix, ROOT),
        `prefix ${JSON.stringify(prefix)} of ${JSON.stringify(fixture)}`,
      );
    }
  }
});

test('every arbitrary three-way split of every fixture matches the full parser', () => {
  for (const fixture of FIXTURES) {
    for (let first = 0; first <= fixture.length; first += 1) {
      for (let second = first; second <= fixture.length; second += 1) {
        const cache = createArtifactPathCache();
        const chunks = [
          fixture.slice(0, first),
          fixture.slice(first, second),
          fixture.slice(second),
        ];
        let grown = '';
        for (const chunk of chunks) {
          grown += chunk;
          deepStrictEqual(
            cache.pathsFor(grown, ROOT),
            artifactPaths(grown, ROOT),
            `chunks ${JSON.stringify(chunks)} at ${JSON.stringify(grown)}`,
          );
        }
      }
    }
  }
});

test('random character streams match the full parser at every append', () => {
  const random = pseudoRandom(0xa71fac7);
  const alphabet = '```\n\n[]{}()./\\%!~ `a1pngpdf \t-';
  for (let run = 0; run < 80; run += 1) {
    const cache = createArtifactPathCache();
    let text = '';
    const steps = 1 + Math.floor(random() * 14);
    for (let step = 0; step < steps; step += 1) {
      const chunk = Array.from(
        { length: 1 + Math.floor(random() * 8) },
        () => alphabet[Math.floor(random() * alphabet.length)] ?? '',
      ).join('');
      text += chunk;
      deepStrictEqual(
        cache.pathsFor(text, ROOT),
        artifactPaths(text, ROOT),
        `after appending ${JSON.stringify(chunk)} → ${JSON.stringify(text)}`,
      );
    }
  }
});

test('random line/chunk streams match the full parser at every append', () => {
  const random = pseudoRandom(0xfeed51);
  const lines = [
    '',
    'Saved ./plots/a.png',
    'and ./reports/b.pdf',
    '[chart](./plots/c.png "title")',
    '[broken link alt',
    'still alt](./plots/d.png)',
    '`./plots/space name.png`',
    '![img](./img/e.gif)',
    '```sh',
    '```',
    '~~~mermaid',
    '~~~',
    'graph TD;',
    './inside/fence.png',
    'text ]( ./plots/f.png)',
    'dot ./a/.hidden/x.png',
    'absolute /work/demo/reports/g.pdf',
    '[a](b [c) ./plots/h.png',
  ];
  for (let run = 0; run < 60; run += 1) {
    const cache = createArtifactPathCache();
    let text = '';
    const steps = 1 + Math.floor(random() * 12);
    for (let step = 0; step < steps; step += 1) {
      const line = lines[Math.floor(random() * lines.length)] ?? '';
      // Sometimes split a line in the middle, like a token delta.
      let chunk = random() < 0.75 ? `${line}\n` : line;
      if (chunk.length > 2 && random() < 0.3) {
        const cut = 1 + Math.floor(random() * (chunk.length - 1));
        chunk = chunk.slice(0, cut);
      }
      text += chunk;
      deepStrictEqual(
        cache.pathsFor(text, ROOT),
        artifactPaths(text, ROOT),
        `after appending ${JSON.stringify(chunk)} → ${JSON.stringify(text)}`,
      );
    }
  }
});

test('a long code fence streams without changing the settled answer', () => {
  const cache = createArtifactPathCache();
  let text = 'Before ./plots/a.png\n```ts\n';
  deepStrictEqual(cache.pathsFor(text, ROOT), artifactPaths(text, ROOT));
  for (let i = 0; i < 120; i += 1) {
    text += `const line${i} = "./plots/not-an-artifact-${i}.png";\n`;
    deepStrictEqual(cache.pathsFor(text, ROOT), artifactPaths(text, ROOT));
  }
  text += '```\nAfter ./reports/b.pdf\n';
  deepStrictEqual(cache.pathsFor(text, ROOT), artifactPaths(text, ROOT));
  deepStrictEqual(cache.pathsFor(text, ROOT), ['plots/a.png', 'reports/b.pdf']);
});

test('a workspace change and a rewrite restart identically', () => {
  const cache = createArtifactPathCache();
  const text = 'Saved ./plots/a.png and /work/demo/reports/a.pdf\n';
  deepStrictEqual(cache.pathsFor(text, ROOT), artifactPaths(text, ROOT));
  deepStrictEqual(
    cache.pathsFor(text, '/work/demo/'),
    artifactPaths(text, '/work/demo/'),
  );
  deepStrictEqual(cache.pathsFor(text, '/other/ws'), artifactPaths(text, '/other/ws'));
  deepStrictEqual(cache.pathsFor(text, ''), artifactPaths(text, ''));
  deepStrictEqual(cache.pathsFor(text, ROOT), artifactPaths(text, ROOT));

  const rewritten = 'Totally different ./plots/new.png\n';
  deepStrictEqual(cache.pathsFor(rewritten, ROOT), artifactPaths(rewritten, ROOT));
  const truncated = 'Totally ./plots/new.png';
  deepStrictEqual(cache.pathsFor(truncated, ROOT), artifactPaths(truncated, ROOT));
  const grown = `${truncated} and ./reports/later.pdf\n`;
  deepStrictEqual(cache.pathsFor(grown, ROOT), artifactPaths(grown, ROOT));
  deepStrictEqual(
    cache.pathsFor(grown, ROOT),
    ['plots/new.png', 'reports/later.pdf'],
  );
});

test('the MAX_RESULTS cap is identical when paths stream in', () => {
  const lines: string[] = [];
  for (let i = 0; i < 620; i += 1) lines.push(`./plots/p${i}.png`);
  const full = `${lines.join('\n')}\n/work/demo/reports/tail.pdf`;
  const cache = createArtifactPathCache();
  for (let end = 0; end < full.length; end += 500) {
    const prefix = full.slice(0, Math.min(end + 500, full.length));
    deepStrictEqual(
      cache.pathsFor(prefix, ROOT),
      artifactPaths(prefix, ROOT),
      `cap prefix ending at ${prefix.length}`,
    );
  }
  const answer = cache.pathsFor(full, ROOT);
  deepStrictEqual(answer, artifactPaths(full, ROOT));
  equal(answer.length, 500);
  equal(answer[0], 'plots/p0.png');
});

test('crossing MAX_INPUT empties the answer and a rewrite recovers', () => {
  const cache = createArtifactPathCache();
  let text = '';
  const unit = 'Saved ./plots/chart.png and ./reports/a.pdf\n';
  const chunks: string[] = [];
  while (text.length <= 100_400) {
    const chunk = unit.repeat(100);
    text += chunk;
    chunks.push(chunk);
  }
  let grown = '';
  for (const chunk of chunks) {
    grown += chunk;
    deepStrictEqual(
      cache.pathsFor(grown, ROOT),
      artifactPaths(grown, ROOT),
      `input-length prefix ending at ${grown.length}`,
    );
  }
  deepStrictEqual(cache.pathsFor(grown, ROOT), []);
  const recovered = 'Now ./plots/recovered.png\n';
  deepStrictEqual(cache.pathsFor(recovered, ROOT), artifactPaths(recovered, ROOT));
  ok(cache.pathsFor(recovered, ROOT).includes('plots/recovered.png'));
});
