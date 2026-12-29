// Pure draft transformations. Nothing here reads a live buffer, memory or a file.
import type { ForkMessage, ProviderModels } from '../../contracts/types';
import type { Locale } from '../../lib/i18n';
import { compactionModelGroups, visibleModelGroups } from '../../lib/compaction-model.ts';
import { isApprovalOrControlMessage, sanitizeConversationText } from '../../lib/conversation-safety.ts';

export const MAX_CONTEXT = 12_000;
const headings = {
  goal: { en: 'Goal', es: 'Objetivo' },
  constraints: { en: 'Constraints & Preferences', es: 'Requisitos y preferencias' },
  progress: { en: 'Progress', es: 'Estado del trabajo' },
  decisions: { en: 'Key Decisions', es: 'Decisiones clave' },
  files: { en: 'Files & Critical Context', es: 'Archivos y contexto' },
  checks: { en: 'Verification', es: 'Verificación' },
  next: { en: 'Next Steps', es: 'Próximos pasos' },
  blocked: { en: 'Blocked', es: 'Bloqueos' },
};
type SectionKey = keyof typeof headings;
export interface Section { key: SectionKey; enabled: boolean; text: string }
const keys = Object.keys(headings) as SectionKey[];
const sectionsByHeading = new Map<string, SectionKey>();
for (const key of keys) {
  for (const title of Object.values(headings[key])) sectionsByHeading.set(title.toLowerCase(), key);
}
sectionsByHeading.set('critical context', 'files');
sectionsByHeading.set('contexto crítico', 'files');

export function heading(key: SectionKey, locale: Locale) {
  return headings[key][locale];
}

export function modelGroups(providers: ProviderModels[], summary: boolean) {
  return summary ? compactionModelGroups(providers) : visibleModelGroups(providers);
}

export function modelPair(value: string) {
  // Model IDs can themselves contain slashes (e.g. OpenRouter).
  const split = value.indexOf('/');
  return { provider: value.slice(0, split), modelId: value.slice(split + 1) };
}

export function clean(raw: string) {
  const text = raw.split(/^--- (?:File|Attached file|PDF): /m, 1)[0]
    .replace(/^\[Requested tool:.*$/gm, '')
    .replace(/```(?:nabla-task|bash|console|shell|sh|log)\b[\s\S]*?(?:```|$)/gi, '')
    .replace(/<\/?(?:conversation|conversation_history|nabla_environment|nabla_fork_context)>/gi, '')
    .split(/\r?\n/)
    .filter(line => !line.trim() || !isApprovalOrControlMessage(line))
    .join('\n');
  return sanitizeConversationText(text);
}

export function cleanSource(rows: ForkMessage[]) {
  const messages: ForkMessage[] = [];
  let redacted = false;
  const seen = new Set<string>();
  for (const row of rows) {
    if (!['checkpoint', 'user', 'assistant'].includes(row.role)) continue;
    const result = clean(row.text);
    redacted ||= result.redacted;
    if (isApprovalOrControlMessage(result.text) || seen.has(result.text)) continue;
    seen.add(result.text);
    messages.push({ role: row.role, text: result.text });
  }
  const input = messages.map(({ role, text }) => `[${role}] ${text}`).join('\n\n');
  return { messages, input, redacted };
}

// Keep unknown headings editable instead of dropping model output. Pi's
// Progress subheadings only split out Blocked, which is opt-in on review.
export function splitSummary(summary: string): Section[] {
  const bodies = new Map<SectionKey, string[]>();
  let current: SectionKey = 'progress';
  for (const line of clean(summary).text.split('\n')) {
    const title = /^#{1,3}\s+(.+?)\s*$/.exec(line)?.[1]?.toLowerCase();
    if (title) {
      const known = sectionsByHeading.get(title);
      if (known) { current = known; continue; }
      if (['done', 'in progress', 'en curso', 'hecho'].includes(title)) current = 'progress';
    }
    if (!bodies.has(current)) bodies.set(current, []);
    bodies.get(current)!.push(line);
  }
  return keys.map(key => ({ key, enabled: key !== 'blocked', text: bodies.get(key)?.join('\n').trim() ?? '' }));
}

function excerpt(text: string, limit: number) {
  if (text.length <= limit) return text;
  return text.slice(0, limit - 1).replace(/[\uD800-\uDBFF]$/, '') + '…';
}

export function localDraft(messages: ForkMessage[]): Section[] {
  const prior = messages.find(m => m.role === 'checkpoint');
  const sections = splitSummary(prior?.text ?? '');
  const objective = sections.find(s => s.key === 'goal')!;
  const goal = objective.text ? undefined : messages.find(m => m.role === 'user');
  if (goal) objective.text = excerpt(goal.text, 1400);
  const tail = messages.filter(m => m !== goal && m.role !== 'checkpoint').slice(-4);
  for (const row of tail) {
    const key = row.role === 'user' ? 'constraints' : 'progress';
    const section = sections.find(s => s.key === key)!;
    section.text = [section.text, excerpt(row.text, 960)].filter(Boolean).join('\n\n');
  }
  return sections;
}

export function renderSummary(sections: Section[], locale: Locale) {
  return sections.filter(s => s.enabled && s.text.trim())
    .map(s => `## ${heading(s.key, locale)}\n${s.text.trim()}`).join('\n\n');
}
