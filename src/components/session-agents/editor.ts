import type { AgentProfile, SessionAgents, SessionAgentOverrides, SessionProfileOverride } from '@/contracts/types';

export type Mode = 'inherit' | 'off' | 'custom';
export interface ProfileRow {
  base: AgentProfile;
  change: SessionProfileOverride;
}
const key = (name: string) => name.trim().toLowerCase();

export function modeOf(value: SessionAgentOverrides): Mode {
  if (value.disabled) return 'off';
  return value.profiles.length ? 'custom' : 'inherit';
}

// Keep inherited values out of the draft. Changing the global model tomorrow
// must reach a session where only a different profile's effort was overridden.
export function editableRows(view: SessionAgents): ProfileRow[] {
  const matching = new Map(view.overrides.profiles.map(p => [key(p.name), p]));
  if (!view.global.enabled) return [];
  return view.global.profiles.filter(p => p.enabled).map(base => {
    const saved = matching.get(key(base.name));
    const change = { name: base.name, disabled: saved?.disabled ?? false,
      model: saved?.model ?? null, effort: saved?.effort ?? null };
    return { base, change };
  });
}

export function changesFor(mode: Mode, rows: ProfileRow[], original: SessionAgentOverrides): SessionAgentOverrides {
  if (mode === 'inherit') return { disabled: false, profiles: [] };
  const visible = new Set(rows.map(row => key(row.base.name)));
  // Preserve dormant restrictions on globally unavailable profiles until reset.
  const profiles = original.profiles.filter(p => !visible.has(key(p.name)));
  for (const { change } of rows) {
    if (change.disabled || change.model || change.effort) profiles.push({ ...change });
  }
  return { disabled: mode === 'off', profiles };
}
