// An idle grace, not an eviction deadline: keep hot sessions even overnight.
export const IDLE_MS = 15 * 60 * 1000;
const WARM = 3;

export class IdleSessions {
  private readonly last = new Map<string, number>();

  touch(id: string, now = Date.now()): void {
    this.last.set(id, now);
  }

  candidate(ids: readonly string[], protectedNow: (id: string) => boolean, now = Date.now()): string | null {
    const live = new Set(ids);
    for (const id of this.last.keys()) if (!live.has(id)) this.last.delete(id);
    for (const id of live) {
      if (!this.last.has(id) || protectedNow(id)) this.touch(id, now);
    }
    if (live.size <= WARM) return null;
    const oldest = [...this.last].sort((a, b) => a[1] - b[1])[0];
    return oldest && now - oldest[1] >= IDLE_MS ? oldest[0] : null;
  }
}
