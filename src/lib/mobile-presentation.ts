// Stateless presentation rules. Times in RemotePeer are Unix seconds, not JS milliseconds.
import type { RemoteMethods, RemoteRun, VoicePackStatus } from '../contracts/types';

export function relativeActivity(at: number, now: number, locale: string) {
  if (!Number.isFinite(at) || at <= 0) return null;
  const seconds = now - at;
  if (seconds < 60) return '';
  const units = seconds >= 86400 ? 'day' : seconds >= 3600 ? 'hour' : 'minute';
  const amount = Math.floor(seconds / { day: 86400, hour: 3600, minute: 60 }[units]);
  return new Intl.RelativeTimeFormat(locale).format(-amount, units);
}

export function swipeAction(startX: number, dx: number, dy: number, atTop: boolean) {
  if (startX <= 24 && dx >= 64 && dx > 2 * Math.abs(dy)) return 'back';
  if (atTop && dy >= 80 && dy > 2 * Math.abs(dx)) return 'refresh';
  return null;
}

type Rows = RemoteMethods['sessions.list'][1];
export function recentSessions(data: { peerId: string; workspaceId: number; rows: Rows } | null,
  peerId: string, workspaceId: number | null) {
  return data?.peerId === peerId && data.workspaceId === workspaceId ? data.rows.slice(0, 3) : [];
}

export function splitRuns(runs: RemoteRun[]) {
  const waiting: RemoteRun[] = [], active: RemoteRun[] = [], history: RemoteRun[] = [];
  for (const run of runs) {
    if (run.status === 'waitingForUser') waiting.push(run);
    else if (run.status === 'running' || run.status === 'queued') active.push(run);
    else history.push(run);
  }
  return { waiting, active, history };
}

export function voiceMatches(pack: VoicePackStatus, search: string, lang: string, installed: boolean) {
  const fold = (s: string) => s.normalize('NFD').replace(/\p{M}/gu,'').toLowerCase();
  return (!installed || pack.installed) && (!lang || pack.language.toLowerCase().split('-')[0] === lang)
    && fold(pack.name).includes(fold(search.trim()));
}
