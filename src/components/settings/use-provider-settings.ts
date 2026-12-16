import { computed, ref, type Ref } from "vue";
import { useI18n } from "@/lib/i18n";
import { invalidateProviderModels, loadProviderModels, providerModels, providerModelsError } from "@/lib/provider-models";
import { invalidateUsageSnapshot, refreshUsage } from "@/lib/usage-store";
import {
  commandErrorMessage,
  deleteProvider,
  getSettings,
  listProviders,
  saveSettings,
  setProviderKey,
} from "@/contracts/commands";
import type { AppSettings, ProviderSummary } from "@/contracts/types";

// One instance per open settings dialog, not per mount of the provider tab.
export function useProviderSettings(
  settings: Ref<AppSettings | null>, error: Ref<string | null>, saving: Ref<boolean>,
) {
  const { t } = useI18n();
  /** S1 of `providers-pane.md`: the providers pi knows, as Rust summarizes them. */
  const providers = ref<ProviderSummary[]>([]);
  /** S2: the inline custom-provider form is open. */
  const showProviderForm = ref(false);
  /** S4: the provider whose inline api-key editor is open, `null` when closed. */
  const keyTarget = ref<string | null>(null);
  /** The key being typed. Always empty when the editor opens: never prefilled. */
  const keyDraft = ref("");
  /** A key write is in flight. */
  const savingKey = ref(false);
  /** The provider the removal confirmation is about, `null` when it is closed. */
  const pendingRemoval = ref<ProviderSummary | null>(null);
  const removalOpen = ref(false);
  /** A removal finished, so a write is in flight. */
  const removing = ref(false);
  /**
   * A line the pane shows after a removal that left the settings untouched (S1
   * fallback could not happen). Informational, not an error: nothing failed.
   */
  const warning = ref<string | null>(null);
  /**
   * S4 of `providers-pane-refinements.md`: the provider whose edit dialog is open,
   * by id. One dialog at a time: opening another provider replaces this id.
   */
  const editTargetId = ref<string | null>(null);
  const editOpen = ref(false);
  /**
   * Bumped when pi may have rewritten its cached catalogue behind our back (a
   * finished sign-in). The editor watches it and re-reads its rows, so an open
   * dialog shows the models pi just published without being reopened.
   */
  const editorRefresh = ref(0);

  /** What the edit dialog shows about one provider, wherever pi keeps it. */
  interface EditTarget {
    id: string;
    name: string;
    /** The provider's own API root; `null` when only pi's catalogue knows it. */
    baseUrl: string | null;
    modelCount: number;
    /** `true` when pi's catalogue is its only source: nothing of it is writable. */
    catalogOnly: boolean;
  }

  /**
   * How many models the editor of this provider will list. `providerModels` is the
   * same read the editor does, so a provider whose catalogue an already signed-in
   * account populated shows the models it really has, not the count `models.json`
   * alone would give.
   */
  function modelCountOf(providerId: string, fallback: number): number {
    const entry = providerModels.value.find(
      (item) => item.provider === providerId,
    );
    return entry ? entry.models.length : fallback;
  }

  /**
   * The providers pi's catalogue knows and `models.json` does not: signing in to a
   * subscription is what makes them exist, and there is no configured entry of
   * theirs to activate, key or remove. They are listed so their models are
   * reachable, and editing them is the only write-free action left.
   */
  const catalogOnlyRows = computed(() => {
    const known = new Set(providers.value.map((entry) => entry.id));
    return providerModels.value
      .filter((entry) => !known.has(entry.provider))
      .filter((entry) => entry.models.some((model) => model.source === "catalog"))
      .map((entry) => ({
        id: entry.provider,
        name: entry.name,
        modelCount: entry.models.length,
      }));
  });

  /**
   * S4: the provider the edit dialog shows, resolved from the pane's own lists on
   * every render. A model write refreshes them, and the dialog's details follow the
   * fresh read instead of a stale copy taken when it opened.
   */
  const editTarget = computed<EditTarget | null>(() => {
    const id = editTargetId.value;
    if (id === null) return null;
    const configured = providers.value.find((entry) => entry.id === id);
    if (configured) {
      return {
        id: configured.id,
        name: configured.name,
        baseUrl: configured.baseUrl,
        modelCount: modelCountOf(configured.id, configured.modelCount),
        catalogOnly: false,
      };
    }
    const catalogOnly = catalogOnlyRows.value.find((row) => row.id === id);
    if (!catalogOnly) return null;
    return {
      id: catalogOnly.id,
      name: catalogOnly.name,
      // pi's catalogue carries model data, not an endpoint: there is no URL to
      // show and none was read.
      baseUrl: null,
      modelCount: catalogOnly.modelCount,
      catalogOnly: true,
    };
  });

  /**
   * S2 of `providers-pane-refinements.md`: the ids pi already has in `models.json`.
   * The accounts block probes these first, so its first wave asks for the providers
   * the human can see configured instead of walking the fixed list from the top.
   * It is the same read the list below renders, so it costs no extra call.
   */
  const configuredProviderIds = computed(() =>
    providers.value.map((entry) => entry.id),
  );

  /**
   * S5 of `providers-pane.md`: build-time switches, read the same way the palette
   * and the hero copy are. ON BY DEFAULT — only an explicit `0`/`false`/`off`
   * (any case, surrounding spaces ignored) turns a section off, so a build without
   * these variables configured shows the features instead of hiding them.
   */
  function readFlag(name: string): boolean {
    const value = (import.meta.env as Record<string, string | undefined>)[name];
    const normalized = (value ?? "").trim().toLowerCase();
    return normalized !== "0" && normalized !== "false" && normalized !== "off";
  }

  /**
   * S5 of `providers-pane.md`: build-time switch, read the same way the palette and
   * the hero copy are. The custom-provider block is the only gated block of this
   * pane.
   */
  const customProvidersEnabled = readFlag("VITE_ENABLE_CUSTOM_PROVIDERS");

  /**
   * S5 of `pi-cli-bridge.md`: the subscription accounts block, gated by the same
   * `readFlag` rule — on by default, off only for an explicit `0`/`false`/`off`.
   * The check lives here, next to the other switch, so `AccountsSection.vue` never
   * declares a second copy of the semantics.
   */
  const providerLoginEnabled = readFlag("VITE_ENABLE_PROVIDER_LOGIN");

  /** S1 of `providers-pane.md`: the provider the next session starts with. */
  const activeProvider = computed(() => settings.value?.provider ?? "");

  /**
   * S1 of `providers-pane.md`: the list is read from pi's own configuration on
   * every open, so a provider added elsewhere shows up instead of going stale.
   */
  async function loadProviders() {
    try {
      providers.value = await listProviders();
    } catch (cause) {
      providers.value = [];
      error.value = commandErrorMessage(cause);
    }
  }

  /**
   * The catalogue is read through the shared store and, when the read fails, its
   * reason is reported on this pane's one error line. The store keeps the previous
   * list on a failure, so the counts and the catalogue-only rows keep rendering
   * instead of collapsing to zero.
   */
  async function refreshModels(options: { force?: boolean } = {}): Promise<void> {
    await loadProviderModels(options);
    if (providerModelsError.value !== null) error.value = providerModelsError.value;
  }

  /**
   * The providers and their models are one read of pi's files: they travel
   * together. This is the path every write takes, so the catalogue is read with
   * `force` — a write must be visible even when a read already answered — and the
   * store's debounce folds the requests of one write into one read.
   */
  async function refreshProviderData(): Promise<void> {
    await Promise.all([loadProviders(), refreshModels({ force: true })]);
  }

  /**
   * A sign-in finished: pi may have written its cached catalogue, so both lists are
   * read again and an open editor is told (it re-reads its own rows). Nothing is
   * guessed from the login itself. The forced catalogue read is also what hands the
   * new models to the chat's picker, which renders the same shared list.
   */
  function refreshUsageAfterAccountChange(): void {
    // Quotas belong to the account and endpoint that produced them: drop the old
    // epoch and collect a fresh snapshot in the background.
    invalidateUsageSnapshot();
    void refreshUsage();
  }

  function handleSignedIn() {
    editorRefresh.value += 1;
    void refreshProviderData();
    refreshUsageAfterAccountChange();
  }

  /**
   * A model write landed: the counts and the catalogue-only rows may have changed,
   * so both lists are read again. The write already refreshed the shared catalogue
   * (the read the editor does before it emits), and this one keeps the pane's own
   * summary honest — the same two reads a save cost before the catalogue was
   * shared.
   */
  function handleModelsChanged() {
    void refreshProviderData();
  }

  /**
   * S1 of `providers-pane.md`: clicking a provider makes it the active one by
   * persisting `settings.provider`.
   *
   * `settings.model` is left exactly as it is: this pane has no catalogue to check
   * it against, and the chat composer owns that choice (L4 of the task doc).
   */
  async function handleProviderActivate(providerId: string) {
    if (saving.value || providerId === activeProvider.value) return;
    saving.value = true;
    error.value = null;
    try {
      const current = await getSettings();
      settings.value = await saveSettings({ ...current, provider: providerId });
    } catch (cause) {
      error.value = commandErrorMessage(cause);
    } finally {
      saving.value = false;
    }
  }

  /**
   * S4: opens the inline api-key editor for one provider. The field always starts
   * empty — Rust never sends the key, so there is nothing to prefill.
   */
  function toggleKeyEditor(entry: ProviderSummary) {
    if (keyTarget.value === entry.id) {
      closeKeyEditor();
      return;
    }
    keyTarget.value = entry.id;
    keyDraft.value = "";
    error.value = null;
  }

  function closeKeyEditor() {
    keyTarget.value = null;
    keyDraft.value = "";
  }

  /**
   * S4: stores the typed key through `set_provider_key`, which rewrites
   * `providers.<id>.apiKey` in pi's plain-text file (backup + atomic write). Rust
   * answers with the summary the file now holds, so the row is refreshed from it
   * instead of guessing, and "key set" appears because the file says so.
   *
   * An empty field cannot be submitted (the button is disabled), and the typed key
   * is dropped once the write lands.
   */
  async function handleSaveKey() {
    const target = keyTarget.value;
    const key = keyDraft.value.trim();
    if (!target || key === "" || savingKey.value) return;
    savingKey.value = true;
    error.value = null;
    try {
      const summary = await setProviderKey(target, key);
      providers.value = providers.value.map((entry) =>
        entry.id === summary.id ? summary : entry,
      );
      void refreshModels({ force: true });
      refreshUsageAfterAccountChange();
      closeKeyEditor();
    } catch (cause) {
      // A rejected key keeps the editor open with what was typed.
      error.value = commandErrorMessage(cause);
    } finally {
      savingKey.value = false;
    }
  }

  /**
   * S4 of `providers-pane-refinements.md`: opens the edit dialog of one provider.
   * The row keeps only actions; the details and the models of that provider live
   * in the dialog, which is keyboard reachable like every other dialog of the app.
   */
  function openEditor(entry: { id: string }) {
    editTargetId.value = entry.id;
    editOpen.value = true;
    error.value = null;
  }

  /** Opens the removal confirmation for one provider (S1/S3). */
  function requestRemove(entry: ProviderSummary) {
    pendingRemoval.value = entry;
    removalOpen.value = true;
    error.value = null;
    warning.value = null;
  }

  /**
   * S3: removes one provider from pi's configuration after confirmation, then
   * re-reads the list (Rust may have had nothing to remove).
   *
   * S1 fallback: if the removed provider was the active one, the first remaining
   * provider becomes active; with none left, the settings are left untouched and
   * the pane says so instead of writing a provider the file no longer has.
   */
  async function confirmRemove() {
    const target = pendingRemoval.value;
    if (!target || removing.value) return;
    removalOpen.value = false;
    pendingRemoval.value = null;
    removing.value = true;
    error.value = null;
    warning.value = null;
    // Drop the deleted provider's quota immediately, before the delete and
    // catalogue awaits, regardless of whether the dialog unmounts mid-flow.
    invalidateUsageSnapshot();
    try {
      // An editor left open on the removed row would have no provider to write.
      if (keyTarget.value === target.id) closeKeyEditor();
      // S4: the same goes for the edit dialog of the row that is going away.
      if (editTargetId.value === target.id) {
        editTargetId.value = null;
        editOpen.value = false;
      }
      const removed = await deleteProvider(target.id);
      await refreshProviderData();
      refreshUsageAfterAccountChange();
      if (!removed) {
        // The entry was already gone from the file: report it instead of
        // pretending the removal happened.
        warning.value = t("settings.providers.remove.missing");
        return;
      }
      if (target.id !== activeProvider.value) return;
      const remaining = providers.value[0];
      if (!remaining) {
        warning.value = t("settings.providers.remove.activeWarning");
        return;
      }
      const current = await getSettings();
      settings.value = await saveSettings({
        ...current,
        provider: remaining.id,
      });
    } catch (cause) {
      error.value = commandErrorMessage(cause);
    } finally {
      removing.value = false;
    }
  }

  /**
   * S2 of `providers-pane.md`: a saved provider lands in pi's file, so the list is
   * re-read instead of patched locally — Rust is the one that knows the stored
   * name and model count (an empty name falls back to the id there).
   */
  function handleProviderSaved(_summary: ProviderSummary) {
    showProviderForm.value = false;
    void refreshProviderData();
    refreshUsageAfterAccountChange();
  }

  function openProviders() {
    showProviderForm.value = false;
    closeKeyEditor();
    pendingRemoval.value = null;
    removalOpen.value = false;
    editTargetId.value = null;
    editOpen.value = false;
    savingKey.value = false;
    removing.value = false;
    warning.value = null;
    void loadProviders();
    invalidateProviderModels();
    void refreshModels();
  }

  return {
    providers,
    showProviderForm,
    keyTarget,
    keyDraft,
    savingKey,
    pendingRemoval,
    removalOpen,
    removing,
    warning,
    editOpen,
    editorRefresh,
    modelCountOf,
    catalogOnlyRows,
    editTarget,
    configuredProviderIds,
    customProvidersEnabled,
    providerLoginEnabled,
    activeProvider,
    handleSignedIn,
    handleModelsChanged,
    handleProviderActivate,
    toggleKeyEditor,
    closeKeyEditor,
    handleSaveKey,
    openEditor,
    requestRemove,
    confirmRemove,
    handleProviderSaved,
    saving,
    openProviders,
  };
}
