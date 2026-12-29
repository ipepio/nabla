import type { SessionSummary } from '@/contracts/types';

// Only hints for presenting controls. Rust resolves the index row and verifies
// the file/header; no command accepts a path from the webview.
export function eligibleSource(row: Pick<SessionSummary, 'piSessionPath' | 'parentSessionId'>) {
  return row.parentSessionId == null && !/(?:^|[\\/])task-[^\\/]*\.jsonl$/i.test(row.piSessionPath);
}

export function isFork(path?: string) {
  return !!path && /(?:^|[\\/])\d+-fork-[0-9a-f]{32}\.jsonl$/.test(path);
}
