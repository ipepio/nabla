// Local and linked devices submit to the same workstation queue. Only the owner drains it.
export function decideDelivery(buffer: { busy?: boolean; compacting?: boolean; status?: string | null; queue: readonly unknown[] } | null, enabled: boolean) {
  if (!buffer) return 'send';
  if (buffer.queue.length >= 16) return 'refuse';
  if (buffer.status === 'spawning') return 'queue';
  if (buffer.busy || buffer.compacting || buffer.queue.length) return enabled ? 'queue' : 'refuse';
  return 'send';
}
export function queueIndex(queue: readonly {id: string}[], id: string) {
  return queue.findIndex(entry => entry.id === id);
}
const pending = new Set<string>();
export async function answerOnce(session: string, id: string, send: () => Promise<void>) {
  const key = JSON.stringify([session, id]);
  if (pending.has(key)) throw Error('Answer pending');
  pending.add(key);
  try { await send(); } finally { pending.delete(key); }
}
