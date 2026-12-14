import test from 'node:test';
import assert from 'node:assert/strict';
import { composerPrediction } from '../src/components/chat/composer-prediction.ts';
import { createNextPromptCache } from '../src/components/chat/next-prompt.ts';

const predict = (text: string, candidates: string[] = []) => composerPrediction({
  text, candidates, emptySuggestion: '', disabled: false, composing: false, menuOpen: false,
});
test('no placeholder insertion; offline completions work with an empty history', () => {
  assert.equal(predict(''), null);
  assert.equal(predict('Revi')?.text, 'Revisa los cambios');
  assert.equal(predict('run the')?.suffix, ' tests');
  assert.equal(predict('ahora implem')?.text, 'ahora implementa');
  assert.equal(predict('mira @impl'), null);
  assert.equal(predict('/rev'), null);
  assert.equal(predict('Revi', ['revisa esto'])?.text, 'Revisa esto');
});
test('follow-ups share in-flight calls by turn only and clear on opt-out', async () => {
  let calls = 0;
  const cache = createNextPromptCache(async (_w, _s, user, answer) => {
    calls++; assert.equal(user, 'u'); assert.equal(answer, 'a'); return ' follow up ';
  });
  const get = (key: string) => cache.get(key, 1, 2, 'u', 'a');
  assert.deepEqual(await Promise.all([get('a'), get('a')]), ['follow up', 'follow up']);
  assert.equal(calls, 1);
  await get('b'); cache.clear(); await get('a'); assert.equal(calls, 3);
});
