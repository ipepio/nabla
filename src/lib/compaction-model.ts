// Options for the optional compaction-summary model in Settings → Chat.
// The same model catalogue the composer and subagent pane use is the source;
// this module only filters what Pi can actually run and formats the list.
import type { ProviderModels } from "@/contracts/types";

export interface CompactionModelOption {
  /** Stored as `provider/model`. */
  value: string;
  label: string;
}

export interface CompactionModelGroup {
  provider: string;
  name: string;
  options: CompactionModelOption[];
}

/** Compact window label, e.g. `272k` or `1M`; empty when unknown. */
export function formatContextWindow(tokens: number | null): string {
  if (tokens == null || tokens <= 0) return "";
  if (tokens >= 1_000_000) {
    const millions = tokens / 1_000_000;
    return `${Number.isInteger(millions) ? millions : millions.toFixed(1).replace(/\.0$/, "")}M`;
  }
  if (tokens >= 1_000) return `${Math.round(tokens / 1_000)}k`;
  return String(tokens);
}

/**
 * Models a Pi session can select for its compaction summary: enabled, visible
 * and not an ACP provider (those agents manage their own context and never run
 * Pi's compaction hook).
 */
export function compactionModelGroups(
  providers: readonly ProviderModels[],
): CompactionModelGroup[] {
  return visibleModelGroups(providers.filter(entry => !entry.provider.startsWith('acp:')));
}

/** The same enabled, non-hidden catalogue for a destination (Pi or ACP). */
export function visibleModelGroups(providers: readonly ProviderModels[]): CompactionModelGroup[] {
  return providers
    .map((entry) => ({
      provider: entry.provider,
      name: entry.name.trim() === "" ? entry.provider : entry.name,
      options: entry.models
        .filter((model) => model.enabled && !model.hidden)
        .map((model) => {
          const window = formatContextWindow(model.contextWindow);
          const name = model.name.trim() === "" ? model.id : model.name;
          return {
            value: `${entry.provider}/${model.id}`,
            label: window === "" ? name : `${name} · ${window}`,
          };
        }),
    }))
    .filter((group) => group.options.length > 0);
}

/** Every selectable `provider/model` value, for detecting a removed model. */
export function compactionModelValues(groups: readonly CompactionModelGroup[]): Set<string> {
  return new Set(groups.flatMap((group) => group.options.map((option) => option.value)));
}
