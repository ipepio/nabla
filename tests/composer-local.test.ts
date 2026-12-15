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
test('predicts a short continuation from the end of a new sentence, including after a space', () => {
  const history = ['ayer probamos el panel de uso con dos cuentas'];
  assert.equal(predict('hoy probamos el ', history)?.suffix, 'panel de uso');
  assert.equal(predict('hoy probamos el pa', history)?.suffix, 'nel de uso');
  assert.equal(predict('hoy probamos el panel', history)?.suffix, ' de uso con');
  assert.equal(predict('ahora vamos a probar esto a ver ')?.suffix, 'cómo se comporta');
  assert.equal(predict('ahora vamos a probar esto a ver com')?.suffix, 'o se comporta');
  assert.equal(predict('en esta rama vamos a ')?.suffix, 'probar los cambios');
  assert.equal(predict('next run the ')?.suffix, 'tests');
});

test('specific context outranks a recent word; one letter never replays an old message', () => {
  const history = ['acabo de activar la sugerencia', 'mira el comportamiento extraño'];
  assert.equal(predict('a', history), null);
  assert.equal(predict('a ver com', history)?.suffix, 'o se comporta');
  assert.equal(predict('nada que ver con @rev', history), null);
  assert.equal(predict('absolutamente desconocido ', history), null);
  assert.equal(predict('la última vez, revisa los ')?.suffix, 'cambios');
  assert.equal(predict('prueba ', ['prueba la interfaz', 'prueba el panel', 'prueba el panel nuevo'])?.suffix, 'el panel');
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
