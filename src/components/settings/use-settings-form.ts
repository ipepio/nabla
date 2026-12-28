import { onUnmounted, computed, ref } from "vue";
import { useAppearance } from "@/lib/appearance";
import {
  acpPreferences,
  applyPreferences,
  compactionModel,
  contextOptions,
  enabledTools,
  notificationPreferences,
  preventiveCompaction,
  queueMessages,
  nextPromptEnabled,
  nextPromptModel,
  predictiveTextEnabled,
  showReasoning,
  showChatPreviews,
  showResponseMetrics,
  showToolDetails,
  webSearchCredentials,
  webSearchEnabled,
  webSearchInstance,
} from "@/lib/preferences";
import { checkNotificationPermission, type NotificationPermissionState } from "@/lib/notifications";
import { agentsConfigDirty, agentsConfigSaving, discardAgentsChanges, saveAgentsDraft } from "@/lib/agent-profiles";
import { useI18n } from "@/lib/i18n";
import type { ThemeMode } from "@/lib/theme";
import { commandErrorMessage, configFilePath, getSettings, openConfigFile, saveSettings } from "@/contracts/commands";
import type { AppSettings } from "@/contracts/types";

// Dialog lifetime: switching sections must never discard unsaved drafts.
export function useSettingsForm() {
  const { locale, setLocale, t } = useI18n();
  /** Persisted preferences, `null` until the file is read on open. */
  const settings = ref<AppSettings | null>(null);
  /** S3: the absolute preferences path, resolved by Rust. */
  const configPath = ref<string | null>(null);
  const loading = ref(false);
  const error = ref<string | null>(null);
  /** A write is in flight, so the controls cannot fire twice. */
  const saving = ref(false);
  /** Brief confirmation shown in the modal footer right after a save succeeds. */
  const savedNotice = ref(false);
  let savedNoticeTimer: number | null = null;
  const opening = ref(false);
  /**
   * S3 of `web-search.md`: the two web-search text fields are edited as drafts of
   * their own and written when they are committed, so typing is never a write.
   *
   * A draft, not the shared ref, is what the field is bound to, and that is the fix
   * for the field that wiped itself while typing: `Input` renders a native input
   * with its own internal `v-model` (`src/components/ui/input/Input.vue`), and Vue
   * re-syncs an input's `value` from its props on every patch — so a `:value` bound
   * to a ref that the same keystroke re-renders (through the input's own model) is
   * written back to the DOM mid-typing. Binding the input's own model to a local
   * draft removes the second writer: the only thing that moves the field is what the
   * human types, and the only thing that moves the file is a commit.
   */
  const webSearchInstanceDraft = ref("");
  const webSearchCredentialsDraft = ref("");

  // The applied mode, not the stored one: the ring shows what the app is actually
  // painting, and both agree because opening the dialog applies the stored mode.
  const { mode, setMode } = useAppearance();

  async function loadPreferences() {
    loading.value = true;
    error.value = null;
    try {
      const loaded = await getSettings();
      settings.value = loaded;
      // S3 of `settings-dialog.md`: the file may have been edited outside the app,
      // so the stored mode is applied again on every open. S2 of
      // `i18n-and-settings-polish.md`: same rule for the language. S2/S3 of
      // `chat-preferences-and-queue.md`: same rule for the two chat toggles, which
      // live in the shared module so the chat reads the same values.
      setMode(loaded.theme);
      await setLocale(loaded.language);
      applyPreferences(loaded);
      // S3 of `web-search.md`: the two text fields of the pane are drafts, so they
      // are seeded from what the file just answered — on every open, which is also
      // how a hand edit of `settings.json` reaches the fields. Nothing else writes
      // them while the pane is open: a keystroke only moves the draft.
      webSearchInstanceDraft.value = webSearchInstance.value;
      webSearchCredentialsDraft.value = webSearchCredentials.value;
    } catch (cause) {
      settings.value = null;
      error.value = commandErrorMessage(cause);
    } finally {
      loading.value = false;
    }
  }

  async function loadConfigPath() {
    try {
      configPath.value = await configFilePath();
    } catch (cause) {
      configPath.value = null;
      error.value = commandErrorMessage(cause);
    }
  }

  /**
   * S3 of `settings-dialog.md`: persists the appearance and applies it
   * immediately. The whole file is re-read first so this write cannot clobber a
   * preference another surface changed in the meantime (`save_settings` replaces
   * the file).
   */
  async function handleThemeChange(next: ThemeMode) {
    if (saving.value || mode.value === next) return;
    saving.value = true;
    error.value = null;
    try {
      const current = await getSettings();
      settings.value = await saveSettings({ ...current, theme: next });
      setMode(next);
    } catch (cause) {
      error.value = commandErrorMessage(cause);
    } finally {
      saving.value = false;
    }
  }

  // These options change what reaches the provider. Wait for the host to
  // confirm persistence and projection before claiming a change in the UI.
  async function setContextOption(key: keyof typeof contextOptions, next: boolean) {
    if (saving.value) return;
    saving.value = true;
    error.value = null;
    try {
      const current = await getSettings();
      const saved = await saveSettings({ ...current, [key]: next });
      settings.value = saved;
      contextOptions[key].value = saved[key] === true;
    } catch (cause) {
      error.value = commandErrorMessage(cause);
    } finally {
      saving.value = false;
    }
  }

  async function setNextPromptEnabled(next: boolean) {
    if (saving.value) return;
    saving.value = true;
    error.value = null;
    // Don't claim opt-in on a failed write; revoke locally even if saving fails.
    if (!next) nextPromptEnabled.value = false;
    try {
      const current = await getSettings();
      const saved = await saveSettings({ ...current, suggestNextPrompt: next });
      settings.value = saved;
      if (saved.suggestNextPrompt !== next) {
        error.value = t("settings.general.nextPrompt.saveError");
        return;
      }
      nextPromptEnabled.value = next;
    } catch (cause) {
      error.value = commandErrorMessage(cause);
    } finally {
      saving.value = false;
    }
  }

  const notificationPermission = ref<NotificationPermissionState>("prompt");

  async function refreshNotificationPermission(): Promise<void> {
    notificationPermission.value = await checkNotificationPermission();
  }

  /**
   * S2 of `i18n-and-settings-polish.md`: persists the language and applies it at
   * once, so the dialog itself switches without a reload. The write lands first:
   * a failed save must not leave the UI in a language the file does not record.
   */
  async function handleLanguageChange(next: string) {
    if (saving.value) return;
    saving.value = true;
    error.value = null;
    try {
      const current = await getSettings();
      settings.value = await saveSettings({ ...current, language: next });
      await setLocale(next);
    } catch (cause) {
      error.value = commandErrorMessage(cause);
    } finally {
      saving.value = false;
    }
  }

  /**
   * S2 of `settings-dialog.md`: opens the real preferences file — `settings.json` —
   * with the system's default editor. Rust creates it with the defaults when it
   * does not exist yet, so the action never targets a missing path. S4 of
   * `i18n-and-settings-polish.md` keeps this as the only such action.
   */
  async function handleOpenConfigFile() {
    if (opening.value) return;
    opening.value = true;
    error.value = null;
    try {
      await openConfigFile();
    } catch (cause) {
      error.value = commandErrorMessage(cause);
    } finally {
      opening.value = false;
    }
  }

  /** True when any text draft or subagent draft differs from what is stored. */
  const hasUnsavedDrafts = computed(
    () =>
      agentsConfigDirty.value ||
      webSearchInstanceDraft.value.trim() !== webSearchInstance.value ||
      webSearchCredentialsDraft.value.trim() !== webSearchCredentials.value,
  );

  /**
   * Unified Save action for the persistent modal footer: commits any pending
   * text drafts, writes the current preferences snapshot to `settings.json`, and
   * saves the subagent profiles draft to `agents.json` when dirty.
   */
  async function handleSaveAll(): Promise<void> {
    if (saving.value || agentsConfigSaving.value) return;
    saving.value = true;
    error.value = null;
    savedNotice.value = false;
    try {
      const current = await getSettings();
      const nextInstance = webSearchInstanceDraft.value.trim();
      const nextCredentials = webSearchCredentialsDraft.value.trim();
      const saved = await saveSettings({
        ...current,
        theme: mode.value,
        language: locale.value,
        showReasoning: showReasoning.value,
        showToolDetails: showToolDetails.value,
        suggestNextPrompt: nextPromptEnabled.value,
        suggestNextPromptModel: nextPromptModel.value,
        predictiveText: predictiveTextEnabled.value,
        showResponseMetrics: showResponseMetrics.value,
        showChatPreviews: showChatPreviews.value,
        queueMessages: queueMessages.value,
        preventiveCompaction: preventiveCompaction.value,
        compactionModel: compactionModel.value,
        compactSummaries: contextOptions.compactSummaries.value,
        deduplicateReads: contextOptions.deduplicateReads.value,
        recallWorkspaceMemory: contextOptions.recallWorkspaceMemory.value,
        acp: { ...acpPreferences.value },
        enabledTools: [...enabledTools.value],
        webSearchEnabled: webSearchEnabled.value,
        webSearchInstance: nextInstance,
        webSearchCredentials: nextCredentials,
        notifications: { ...notificationPreferences.value },
      });
      settings.value = saved;
      applyPreferences(saved);
      webSearchInstanceDraft.value = webSearchInstance.value;
      webSearchCredentialsDraft.value = webSearchCredentials.value;
      if (agentsConfigDirty.value) {
        await saveAgentsDraft();
      }
      savedNotice.value = true;
      if (savedNoticeTimer !== null) window.clearTimeout(savedNoticeTimer);
      savedNoticeTimer = window.setTimeout(() => {
        savedNotice.value = false;
        savedNoticeTimer = null;
      }, 3000);
    } catch (cause) {
      error.value = commandErrorMessage(cause);
    } finally {
      saving.value = false;
    }
  }

  function handleDiscardAll(): void {
    if (agentsConfigDirty.value) discardAgentsChanges();
    webSearchInstanceDraft.value = webSearchInstance.value;
    webSearchCredentialsDraft.value = webSearchCredentials.value;
  }

  function openForm() {
    savedNotice.value = false;
    error.value = null;
    void loadPreferences();
    void refreshNotificationPermission();
    void loadConfigPath();
  }

  onUnmounted(() => {
    if (savedNoticeTimer !== null) window.clearTimeout(savedNoticeTimer);
  });

  return {
    settings,
    configPath,
    loading,
    error,
    saving,
    savedNotice,
    opening,
    webSearchInstanceDraft,
    webSearchCredentialsDraft,
    mode,
    locale,
    notificationPermission,
    hasUnsavedDrafts,
    handleSaveAll,
    handleDiscardAll,
    handleThemeChange,
    handleLanguageChange,
    handleOpenConfigFile,
    setNextPromptEnabled,
    setContextOption,
    openForm,
  };
}
