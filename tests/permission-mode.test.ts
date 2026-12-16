import { test } from 'node:test';
import assert from 'node:assert/strict';
import { createPermissionMode } from '../src/lib/permission-mode.ts';

test('a stale mount read cannot undo a switch, and a focus refresh gets the other agent’s change', async () => {
  const late = Promise.withResolvers<'read'>();
  let first = true;
  let actual = 'read';
  const control = createPermissionMode(() => {
    if (first) { first = false; return late.promise; }
    return Promise.resolve(actual);
  }, async mode => actual = mode);
  const old = control.refresh();
  await control.refresh();
  await control.cycle();
  await control.cycle();
  late.resolve('read');
  await old;
  assert.equal(control.mode.value, 'yolo');
  actual = 'read';
  await control.refresh();
  assert.equal(control.mode.value, 'read');
});

test('an unverifiable mode never becomes an implicit permission change', async () => {
  let writes = 0;
  const control = createPermissionMode(async () => { throw Error('unavailable'); }, async mode => { writes++; return mode; });
  await control.refresh();
  await control.cycle();
  assert.equal(control.mode.value, null);
  assert.equal(writes, 0);
});
