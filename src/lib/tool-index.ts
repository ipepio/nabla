// One index per append-only session tool list. Store positions rather than raw
// entries so updates still reach Vue's reactive proxy. Dropping the list also
// releases the index, and a replacement list starts with an empty index.
const indexes = new WeakMap<object, { length: number; byId: Map<string, number> }>();

export function indexedTool<T extends { toolCallId: string }>(tools: readonly T[], id: string): T | undefined {
  let index = indexes.get(tools);
  if (!index || tools.length < index.length) {
    index = { length: 0, byId: new Map() };
    indexes.set(tools, index);
  }
  const end = tools.length;
  for (let i = index.length; i < end; i++) {
    const key = tools[i].toolCallId;
    if (!index.byId.has(key)) index.byId.set(key, i);
  }
  index.length = end;
  const position = index.byId.get(id);
  return position === undefined ? undefined : tools[position];
}
