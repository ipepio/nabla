// Only finished turns enter this cache. Draft changes are not a trigger or payload.
export function createNextPromptCache(request: (workspace: number, session: number, user: string, answer: string) => Promise<string | null>) {
  const pending = new Map<string, Promise<string | null>>();
  return {
    clear: () => pending.clear(),
    get(key: string, workspace: number, session: number, user: string, answer: string) {
      const existing = pending.get(key);
      if (existing) return existing;
      const result = request(workspace, session, user.slice(0, 4000).replace(/[\uD800-\uDBFF]$/, ""),
        answer.slice(-6000).replace(/^[\uDC00-\uDFFF]/, ""))
        .then(value => value?.trim() || null).catch(() => null);
      pending.set(key, result);
      if (pending.size > 64) pending.delete(pending.keys().next().value!);
      return result;
    },
  };
}
