import { test } from 'node:test';
import assert from 'node:assert/strict';
import { cleanSource, localDraft, splitSummary, renderSummary, modelGroups, MAX_CONTEXT } from '../src/components/forks/draft.ts';
import { eligibleSource, isFork } from '../src/components/forks/identity.ts';

const rows = [
  { role: 'user', text: 'Objetivo: corregir el fallo\n\n--- File: info.txt (text) ---\nATTACHED_DATA' },
  { role: 'assistant', text: '<thinking>PRIVATE</thinking>Revisar el módulo de chat.' },
  { role: 'user', text: 'Allow once' },
  { role: 'user', text: 'sí' },
  { role: 'assistant', text: 'Use Bearer abcdef1234567890' },
  { role: 'assistant', text: 'OK.\n```nabla-task\n{"instructions":"NO_REPLAY"}\n```' },
  { role: 'assistant', text: 'Tests: 52 passed.' },
  { role: 'assistant', text: 'Tests: 52 passed.' },
];

test('clean context excludes approvals, attached bodies, thought, task automation and repeat output', () => {
  const { input, redacted } = cleanSource(rows);
  assert.ok(redacted);
  assert.match(input, /corregir el fallo/);
  assert.match(input, /Revisar el módulo/);
  assert.doesNotMatch(input, /ATTACHED_DATA|Allow once|\bsí\b|PRIVATE|abcdef123|NO_REPLAY/);
  assert.equal(input.split('52 passed').length, 2);
});

test('a local draft keeps the goal and recent state; editing and excluding sections changes the actual handoff', () => {
  const source = cleanSource(rows);
  const draft = localDraft(source.messages);
  const result = renderSummary(draft, 'es');
  assert.match(result, /corregir el fallo/);
  assert.match(result, /52 passed/);
  assert.ok(result.length <= MAX_CONTEXT);
  const sections = splitSummary('## Goal\nKeep this\n## Progress\n### Done\nPassed\n### Blocked\nOld failure\n## Next Steps\nContinue');
  const goal = sections.find(s => s.key === 'goal')!;
  goal.text = 'Edited';
  const checked = renderSummary(sections, 'en');
  assert.match(checked, /Edited/); assert.match(checked, /Passed/);
  assert.doesNotMatch(checked, /Old failure|Keep this/);
  for (const s of sections) s.enabled = false;
  assert.equal(renderSummary(sections, 'es'), '');
});

test('credentials, persistent permission labels and truncated private blocks never enter a draft', () => {
  const { input, redacted } = cleanSource([
    { role: 'user', text: '{"password":"example-value-731", "api_key": "another key"}' },
    { role: 'user', text: 'Allow always' },
    { role: 'user', text: 'Permitir siempre' },
    { role: 'assistant', text: 'Useful\n<thinking>never show this' },
    { role: 'user', text: '-----BEGIN PRIVATE KEY-----\nnever show this' },
  ]);
  assert.ok(redacted);
  assert.match(input, /Useful/);
  assert.doesNotMatch(input, /example-value|another key|Allow always|Permitir siempre|never show/);
});

test('model catalogue accepts ACP as destination but not as a Pi summarizer', () => {
  const models = [{ id: 'm/v1', name: 'First', enabled: true }, { id: 'off', enabled: false }, { id: 'secret', enabled: true, hidden: true }];
  const providers = [{ provider: 'p', name: 'First', models }, { provider: 'acp:demo', name: 'Demo', models }];
  assert.deepEqual(modelGroups(providers, true).map(g => g.provider), ['p']);
  assert.equal(modelGroups(providers, false).length, 2);
  assert.deepEqual(modelGroups(providers, false)[0].options.map(m => m.value), ['p/m/v1']);
  assert.ok(eligibleSource({ piSessionPath: '/sessions/11-999.jsonl', parentSessionId: null }));
  assert.ok(!eligibleSource({ piSessionPath: 'C:\\sessions\\task-demo.jsonl', parentSessionId: null }));
  assert.ok(!eligibleSource({ piSessionPath: '/sessions/child.jsonl', parentSessionId: 7 }));
  assert.ok(isFork(`C:\\sessions\\9-fork-${'a'.repeat(32)}.jsonl`));
  assert.ok(!isFork('/sessions/9-999.jsonl'));
});
