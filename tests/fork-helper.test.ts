import { test } from 'node:test';
import assert from 'node:assert/strict';
import { mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
import { join } from 'node:path';
import { tmpdir } from 'node:os';
import { preview, project, summarize } from '../resources/nabla-fork.mjs';

// Model the SDK boundary, not the SDK's branch traversal. No provider or
// AgentSession is needed; omitted rows must not come back as plaintext.
test('read-only projection delegates the tree, edits and kept boundary to Pi, not a linear history', async t => {
  const dir = await mkdtemp(join(tmpdir(), 'nabla-fork-'));
  t.after(() => rm(dir, { recursive: true, force: true }));
  const path = join(dir, 'source.jsonl');
  const entries = [
    { type: 'session', version: 3, id: 'source' },
    { type: 'message', id: '1', parentId: null, message: { role: 'user', content: 'Old turn' } },
    { type: 'message', id: '2', parentId: '1', message: { role: 'toolResult', content: 'PRIVATE' } },
    { type: 'message', id: '3', parentId: '1', message: { role: 'user', content: 'Original' } },
    { type: 'compaction', id: '4', parentId: '3', firstKeptEntryId: '3', summary: 'Prior decisions' },
    { type: 'context_edit', id: '5', parentId: '4', targetId: '3', replacement: { content: 'Correction' } },
  ];
  const raw = entries.map(e => JSON.stringify(e)).join('\n');
  await writeFile(path, raw);
  const sdk = {
    parseSessionEntries: line => [JSON.parse(line)], buildSessionContext(tree) {
      assert.deepEqual(tree.map(e => e.id), ['1', '2', '3', '4', '5']);
      assert.equal(tree[2].parentId, '1');
      assert.equal(tree[3].firstKeptEntryId, '3');
      assert.equal(tree[4].targetId, '3');
      assert.ok(!JSON.stringify(tree).includes('PRIVATE'));
      return { messages: [{ role: 'compactionSummary', summary: tree[3].summary }, { role: 'user', content: tree[4].replacement.content }] };
    }
  };
  assert.deepEqual((await preview(sdk, path)).messages.map(m => m.text), ['Prior decisions', 'Correction']);
  assert.equal(await readFile(path, 'utf8'), raw);
  await writeFile(path, raw + '\n' + JSON.stringify(entries[1]));
  await assert.rejects(preview(sdk, path), /Invalid tree/);
});

// The projection is provided by Pi; test Nabla's positive filter independently.
test('only visible dialogue, the checkpoint and the existing clean context cross the projection', () => {
  const snapshot = project([
    { role: 'system', content: 'SYSTEM' },
    { role: 'compactionSummary', summary: 'Prior decisions' },
    { role: 'custom', customType: 'third-party', content: 'PRIVATE' },
    { role: 'custom', customType: 'nabla.fork.v1', content: 'Reviewed' },
    { role: 'user', content: [{ type: 'image', data: 'IMAGE' }, { type: 'text', text: 'Question' }] },
    { role: 'assistant', content: [{ type: 'thinking', thinking: 'PRIVATE' }, { type: 'toolCall', name: 'bash', arguments: { command: 'SECRET' } }, { type: 'text', text: 'Answer' }] },
    { role: 'toolResult', content: 'LOG' },
    { role: 'assistant', content: 'FAIL', stopReason: 'error' },
  ]);
  assert.deepEqual(snapshot.messages.map(m => m.text), ['Prior decisions', 'Reviewed', 'Question', 'Answer']);
  assert.doesNotMatch(JSON.stringify(snapshot), /SYSTEM|SECRET|PRIVATE|IMAGE|FAIL|LOG/);
});

test('a long session is bounded with an honest truncation flag and keeps its first goal and latest reply', () => {
  const snapshot = project([{ role: 'user', content: 'First goal' }, ...Array.from({ length: 500 }, (_, i) => ({ role: 'assistant', content: i + '文'.repeat(500) })), { role: 'assistant', content: 'Latest reply' }]);
  assert.ok(snapshot.truncated); assert.ok(Buffer.byteLength(JSON.stringify(snapshot)) < 65536);
  assert.equal(snapshot.messages[0].text, 'First goal');
  assert.equal(snapshot.messages.at(-1).text, 'Latest reply');
});

test('summary delegates to the Pi compaction API using the selected model, without tools, replay or fallback', async () => {
  const model = { provider: 'selected', id: 'm/1', contextWindow: 32000 };
  const calls = [];
  const runtime = { streamSimple: (...args) => { calls.push(args); return 'stream'; } };
  const sdk = {
    generateSummary: async (messages, m, _reserve, _key, _headers, signal, focus, _previous, _level, stream) => {
      assert.equal(m, model); assert.ok(!signal.aborted); assert.match(focus, /authority|permission/i);
      assert.match(messages[0].content, /LOCAL PREVIEW/);
      assert.equal(stream(m, {}, {}), 'stream');
      return '## Goal\nA short objective';
    }
  };
  const text = await summarize(sdk, runtime, model, { text: 'LOCAL PREVIEW', language: 'en' });
  assert.ok(text.includes('A short objective'));
  assert.equal(calls.length, 1); assert.equal(calls[0][2].toolChoice, 'none');
  await assert.rejects(summarize(sdk, runtime, { ...model, contextWindow: 100 }, { text: 'oversize' }));
  assert.equal(calls.length, 1);
});
