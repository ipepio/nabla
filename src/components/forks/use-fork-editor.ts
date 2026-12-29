import { computed, onMounted, onUnmounted, ref } from 'vue';
import { cancelFork, createFork, previewFork, summarizeFork } from '@/contracts/commands';
import type { SessionSummary } from '@/contracts/types';
import { compactionModelValues } from '@/lib/compaction-model';
import { locale, t } from '@/lib/i18n';
import { compactionModel } from '@/lib/preferences';
import { loadProviderModels, providerModels } from '@/lib/provider-models';
import { estimateContextTokens, estimateTokens } from '../chat/session-metrics';
import {
  clean, cleanSource, localDraft, MAX_CONTEXT, modelGroups, modelPair,
  renderSummary, splitSummary, type Section,
} from './draft';

const failures = ['emptySource', 'invalidSource', 'changed', 'invalidDraft', 'summaryFailed',
  'modelUnavailable', 'missingSdk', 'busy', 'unavailable'] as const;
function failureKey(cause: unknown) {
  return failures.find(key => key === cause) ?? 'unavailable';
}

/** Each dialog owns a single snapshot. Closing it invalidates every pending
 * callback; the session store is touched only on successful creation. */
export function useForkEditor(source: SessionSummary, created: (row: SessionSummary) => void) {
  const { workspaceId, id: sourceId } = source;
  // A session title may be derived from its first prompt. Never copy it raw.
  const name = clean(source.title ?? '').text.split('\n')[0] || t('session.untitled');
  const title = ref(t('fork.defaultTitle', { name }).slice(0, 120).replace(/[\uD800-\uDBFF]$/, ''));
  const revision = ref('');
  const destination = ref('');
  const summarizer = ref('');
  const input = ref('');
  const local = ref<Section[]>([]);
  const generated = ref<Section[]>([]);
  const mode = ref<'local' | 'generated' | 'input'>('local');
  const sections = computed(() => mode.value === 'generated' ? generated.value : local.value);
  const original = ref(0);
  const truncated = ref(false);
  const redacted = ref(false);
  const error = ref<ReturnType<typeof failureKey> | null>(null);
  const phase = ref<'loading' | 'generating' | 'saving' | null>('loading');
  const destinations = computed(() => modelGroups(providerModels.value, false));
  const summarizers = computed(() => modelGroups(providerModels.value, true));
  const summary = computed(() => renderSummary(sections.value, locale.value));
  const prepared = computed(() => estimateTokens([summary.value]));
  const reduction = computed(() => original.value > prepared.value
    ? Math.round((1 - prepared.value / original.value) * 100) : null);
  const invalid = computed(() => summary.value.length > MAX_CONTEXT || !summary.value || !title.value.trim());
  const stale = computed(() => error.value === 'changed' || error.value === 'invalidSource');
  const canCreate = computed(() => !phase.value && !!revision.value && !stale.value && !invalid.value &&
    mode.value !== 'input' && compactionModelValues(destinations.value).has(destination.value));
  const canGenerate = computed(() => !phase.value && !!revision.value && !stale.value && !!input.value.trim() &&
    compactionModelValues(summarizers.value).has(summarizer.value));
  let request: string | null = null;
  let disposed = false;

  function cancel() {
    const id = request;
    if (!id) return;
    request = null;
    phase.value = null;
    void cancelFork(id).catch(() => {});
  }
  onUnmounted(() => { disposed = true; cancel(); });

  async function run<T>(state: 'loading' | 'generating', operation: (id: string) => Promise<T>, apply: (result: T) => void) {
    const id = crypto.randomUUID();
    request = id;
    phase.value = state;
    error.value = null;
    try {
      const result = await operation(id);
      if (request === id) apply(result);
    } catch (cause) {
      if (request === id) error.value = failureKey(cause);
    } finally {
      if (request === id) { phase.value = null; request = null; }
    }
  }

  function load() {
    revision.value = '';
    mode.value = 'local';
    return run('loading', id => Promise.all([
      previewFork(workspaceId, sourceId, id),
      loadProviderModels({ force: true }).catch(() => undefined),
    ]), ([preview]) => {
      const { snapshot, model } = preview;
      const cleaned = cleanSource(snapshot.messages);
      if (!cleaned.messages.length) throw 'emptySource';
      revision.value = preview.revision;
      original.value = estimateContextTokens(snapshot.sourceChars, '');
      redacted.value = cleaned.redacted;
      truncated.value = snapshot.truncated;
      input.value = cleaned.input;
      local.value = localDraft(cleaned.messages);
      generated.value = [];
      const current = model ? `${model.provider}/${model.model}` : '';
      const preferred = compactionModel.value || current;
      destination.value = compactionModelValues(destinations.value).has(current) ? current : '';
      summarizer.value = compactionModelValues(summarizers.value).has(preferred) ? preferred : '';
    });
  }
  onMounted(load);

  async function generate() {
    if (!canGenerate.value || mode.value !== 'input') return;
    // Never send silently modified text. Show any new redactions before retry.
    const filtered = clean(input.value).text;
    if (filtered !== input.value.trim()) {
      input.value = filtered;
      error.value = 'invalidDraft';
      return;
    }
    return run('generating', id => summarizeFork({
      workspaceId, sourceId, revision: revision.value, ...modelPair(summarizer.value),
      text: filtered, language: locale.value,
    }, id), result => {
      const draft = splitSummary(result);
      if (!draft.some(s => s.text)) throw 'summaryFailed';
      generated.value = draft;
      mode.value = 'generated';
    });
  }

  async function save() {
    if (!canCreate.value) return;
    const safeTitle = clean(title.value).text;
    let changed = safeTitle !== title.value.trim();
    if (changed) title.value = safeTitle;
    for (const section of sections.value.filter(s => s.enabled)) {
      const filtered = clean(section.text).text;
      if (filtered !== section.text.trim()) { section.text = filtered; changed = true; }
    }
    if (changed) { error.value = 'invalidDraft'; return; }
    phase.value = 'saving';
    error.value = null;
    try {
      const row = await createFork({ workspaceId, sourceId, revision: revision.value,
        ...modelPair(destination.value), title: title.value.trim(), summary: summary.value });
      if (!disposed) created(row);
    } catch (cause) {
      error.value = failureKey(cause);
      phase.value = null;
    }
  }
  return { title, mode, sections, generated, destination, destinations, summarizer, summarizers,
    summary, input, original, prepared, reduction, truncated, redacted, phase, error, stale,
    revision, canCreate, canGenerate, save, generate, load, cancel };
}
