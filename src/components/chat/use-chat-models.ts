import type { Ref } from "vue";
import { computed, onMounted, onUnmounted, ref, watch } from "vue";
import {
  commandErrorMessage,
  debugLog,
  getSettings,
  saveSettings,
  subscribeAcpCatalogUpdated,
} from "@/contracts/commands";
import type { AppSettings, SessionDto } from "@/contracts/types";
import { useAppearance } from "@/lib/appearance";
import { takeBootSettings } from "@/lib/boot-settings";
import { loadProviderModels, providerModels, providerModelsError } from "@/lib/provider-models";
import { sessionModelStore, type SessionModelTarget } from "@/lib/session-model";
import { isSessionSpawning, liveIds } from "@/lib/session-store";
import { applyPreferences } from "@/lib/preferences";
import { isDarkMode, type ThemeMode } from "@/lib/theme";

export function useChatModels(
  currentSession: Readonly<Ref<SessionDto | null>>,
  panelError: Ref<string | null>,
  images: Readonly<Ref<readonly unknown[]>>,
) {
  // S5/S7: the model selector's data. `providerModels` is whatever Rust reports
  // from pi's own file — grouped by provider, never a hardcoded list here — and
  // `settings` holds the persisted choice (provider *and* model), which is the
  // effective pair only while no session exists. A session reads its own answer.
  //
  // The catalogue itself comes from `src/lib/provider-models.ts`, the module the
  // settings pane writes to as well: hiding a model there, saving or discovering
  // one, saving a provider or finishing a sign-in reloads that shared list, so this
  // picker reflects the change without reopening anything. A failed read keeps the
  // previous list (the store never blanks it out).
  const settings = ref<AppSettings | null>(null);
  /** A default write for the no-session case; a session has its own `saving`. */
  const savingDefaultModel = ref(false);

  /**
   * The active session's model is its own answer (`get_session_model`), not the
   * global default. The target carries the workspace too: an id alone is not enough
   * to address one session, and a response for another target never paints here.
   */
  const currentModelTarget = computed<SessionModelTarget | null>(() => {
    const current = currentSession.value;
    if (current === null) return null;
    return { workspaceId: current.workspaceId, sessionId: current.sessionId };
  });
  const currentModelEntry = computed(() =>
    sessionModelStore.entry(currentModelTarget.value),
  );
  /** The confirmed pair of THIS session; `null` while loading or after an error. */
  const currentModelInfo = computed(() => currentModelEntry.value?.info ?? null);
  /** The human-readable model name for the header chip; `""` hides the chip. */
  const activeModelLabel = computed(() => {
    const info = currentModelInfo.value;
    if (info === null) return "";
    return (info.name ?? "").trim() || info.id;
  });
  /** The full `provider · id` pair, for the header chip's tooltip. */
  const activeModelPair = computed(() => {
    const info = currentModelInfo.value;
    if (info === null) return "";
    return `${info.provider} · ${info.id}`;
  });

  watch(
    () =>
      [
        currentSession.value?.workspaceId ?? null,
        currentSession.value?.sessionId ?? null,
      ] as const,
    ([workspaceId, sessionId]) => {
      // Selecting a tab only READS the pair. A model is switched when the human
      // picks one, never as a side effect of moving between sessions.
      if (workspaceId === null || sessionId === null) return;
      void sessionModelStore.refresh({ workspaceId, sessionId });
    },
    { immediate: true },
  );

  /**
   * S2 of `models-by-provider.md`: how many models the grouped selector can offer.
   * A disabled model (L3) is not one of them, so a provider whose models are all
   * disabled leaves the selector disabled instead of empty.
   */
  const enabledModelCount = computed(() =>
    providerModels.value.reduce(
      (total, entry) =>
        total + entry.models.filter((model) => model.enabled).length,
      0,
    ),
  );

  /**
   * S2 of `odd/tasks/composer-image-input.md`: the input modalities of the model the
   * composer names, as pi's own catalogue reports them for the effective pair —
   * the active session's own model, or settings only when no session exists.
   * `null` while the catalogue does not answer, which is not evidence either way.
   */
  const selectedModelModalities = computed<string[] | null>(() => {
    const provider = providerModels.value.find(
      (entry) => entry.provider === providerId.value,
    );
    const model = provider?.models.find((entry) => entry.id === modelId.value);
    return model?.modalities ?? null;
  });

  /**
   * S2: the images cannot be sent as things stand, and the reason is explained
   * before anything leaves. Never a model switch: the human chooses the model, and
   * this panel only refuses to pretend.
   *
   * `null` modalities means the catalogue has not answered yet; the authoritative
   * check is Rust's (the live model's own `input` list), and this notice would
   * otherwise flash on every mount.
   */
  const imageInputUnsupported = computed(
    () =>
      images.value.length > 0 &&
      selectedModelModalities.value !== null &&
      !selectedModelModalities.value.includes("image"),
  );

  // S2/S4 of `theme-modes-and-resizable-drawer.md`: the appearance state lives in
  // one module so the sidebar, the empty state and this panel all agree on the
  // mode (the logo variant follows it); `src/lib/theme.ts` stays the only module
  // that applies the palette.
  const { mode: theme, isDark, setMode } = useAppearance();

  /**
   * The model half on screen: the active session's confirmed id, or — only when
   * there is no session — the persisted default. While a session's pair loads or
   * fails, this is `""`: the panel never substitutes settings, the previous
   * session or the first catalogue row for the answer it does not have.
   */
  const modelId = computed(() => {
    if (currentModelTarget.value !== null) return currentModelInfo.value?.id ?? "";
    return settings.value?.model ?? "";
  });

  /** The provider half, with the same session-first rule and no fallback. */
  const providerId = computed(() => {
    if (currentModelTarget.value !== null) {
      return currentModelInfo.value?.provider ?? "";
    }
    return settings.value?.provider ?? "";
  });

  /** The label Rust resolved for the session's pair, when its catalogue knows it. */
  const modelName = computed(() => currentModelInfo.value?.name ?? "");

  /** A switch for the session on screen is in flight (or a no-session default). */
  const modelSaving = computed(() =>
    currentModelTarget.value === null
      ? savingDefaultModel.value
      : currentModelEntry.value?.saving === true,
  );

  /**
   * The model of a spawning session cannot be picked: the child is booting with
   * the pair it already stored, and a new pick would only queue for the next
   * start. Stopped sessions can be chosen — Rust stores it for their next open.
   */
  const modelSpawning = computed(() => {
    const target = currentModelTarget.value;
    return target !== null && isSessionSpawning(target.sessionId);
  });

  const modelDisabled = computed(
    () => modelSaving.value || modelSpawning.value || enabledModelCount.value === 0,
  );

  /**
   * Reads the catalogue through the shared store and reports a failure on this
   * panel's error card. Nothing here owns the list: the store keeps it across
   * panels and across the settings pane's writes, and a failed read leaves the
   * previous answer in place instead of emptying the picker.
   */
  async function refreshProviderModels(options: { force?: boolean } = {}) {
    const list = await loadProviderModels(options);
    // The store resolves instead of rejecting (so joining callers cannot diverge);
    // the reason travels separately and is surfaced where the human can read it.
    if (providerModelsError.value !== null) panelError.value = providerModelsError.value;
    return list;
  }

  /**
   * Coming back from the browser after a subscription sign-in is exactly when pi
   * may have refreshed its catalogue, and the window regaining focus is the moment
   * we learn about it. `force` because the store's answer is usually still fresh by
   * its own rule, and this read exists precisely to replace it.
   */
  const FOCUS_MODEL_REFRESH_TTL_MS = 30_000;
  let lastFocusModelRefresh = 0;

  function handleWindowFocus(): void {
    const now = Date.now();
    if (now - lastFocusModelRefresh < FOCUS_MODEL_REFRESH_TTL_MS) return;
    lastFocusModelRefresh = now;
    void refreshProviderModels({ force: true });
  }

  async function loadSettings() {
    try {
      // S2 of `drawer-responsiveness-oauth.md`: the startup load reuses the payload
      // `main.ts` already read for the language, instead of asking the file a second
      // time before the first paint. `takeBootSettings()` answers `null` once, and
      // this is the only caller — every other settings read in this panel stays a
      // fresh command, because by then the file may have changed.
      settings.value = takeBootSettings() ?? (await getSettings());
      // Apply the persisted mode as soon as the file is read, so the first paint
      // after startup shows the theme the human chose.
      setMode(settings.value.theme);
      // S2/S3 of `chat-preferences-and-queue.md`: the chat preferences live in the
      // shared module, so the settings dialog and this panel read the same values.
      applyPreferences(settings.value);
    } catch (cause) {
      settings.value = null;
      panelError.value = commandErrorMessage(cause);
    }
  }

  /**
   * S2: switches palette and persists the choice. The next mode is computed from
   * the current one; `system` toggles to whatever the OS is *not* showing right
   * now. The whole settings object is re-read first, so this write cannot clobber
   * a preference the drawer changed in the meantime (`save_settings` replaces the
   * file).
   */
  async function handleToggleTheme() {
    const current = theme.value;
    const next: ThemeMode =
      current === "system"
        ? isDarkMode("system")
          ? "light"
          : "dark"
        : current === "dark"
          ? "light"
          : "dark";
    panelError.value = null;
    try {
      const stored = await getSettings();
      settings.value = await saveSettings({ ...stored, theme: next });
      setMode(next);
    } catch (cause) {
      panelError.value = commandErrorMessage(cause);
    }
  }

  /**
   * S2 of `models-by-provider.md` / v8: the model the human picked for the session
   * on screen. The target is captured BEFORE the first `await`, so a response,
   * failure or saving flag can only land on the session the pick was made in.
   *
   * A session is switched through `set_session_model`: Rust confirms the effective
   * pair and stores it for that id. Only after that confirmation is the default for
   * NEW sessions updated, with the pair Rust answered (an alias becomes the model
   * it named). A stopped session stores the pair for its next open; effort is
   * re-applied only when the engine was live when the pick was made. A spawning
   * session is not a switch target at all.
   *
   * With no session there is nothing to switch: the persisted default is the
   * change, exactly as before.
   */
  async function handleSelectModel(choice: { provider: string; model: string }) {
    if (choice.model === "" || choice.provider === "") return;

    // Captured with the target: every later decision belongs to this session even
    // if the human moves to another tab while the bridge is answering.
    const session = currentSession.value;
    if (session !== null) {
      const target: SessionModelTarget = {
        workspaceId: session.workspaceId,
        sessionId: session.sessionId,
      };
      if (isSessionSpawning(target.sessionId)) {
        debugLog("chat model: pick ignored while the session is spawning");
        return;
      }

      const wasLive = liveIds.value.includes(target.sessionId);
      const effort = settings.value?.thinkingLevel ?? null;
      panelError.value = null;
      const result = await sessionModelStore.select(target, choice, {
        wasLive,
        effort,
      });
      if (result.defaultSettings !== null) settings.value = result.defaultSettings;
      if (result.confirmed) {
        // Reload the pair after the explicit pick. The controller's revision guard
        // ensures this older read can never undo the set it follows.
        void sessionModelStore.refresh(target, { keepInfo: true });
      }
      return;
    }

    savingDefaultModel.value = true;
    panelError.value = null;
    try {
      const current = await getSettings();
      settings.value = await saveSettings({
        ...current,
        provider: choice.provider,
        model: choice.model,
      });
    } catch (cause) {
      panelError.value = commandErrorMessage(cause);
    } finally {
      savingDefaultModel.value = false;
    }
  }

  let disposed = false;
  let unlistenAcpCatalog: (() => void) | null = null;

  onMounted(() => {
    window.addEventListener("focus", handleWindowFocus);
    void subscribeAcpCatalogUpdated(() => {
      void refreshProviderModels({ force: true });
    })
      .then((unlisten) => {
        if (disposed) {
          unlisten();
        } else {
          unlistenAcpCatalog = unlisten;
        }
      })
      .catch(() => {});
    // Presentation-only additions (S5): the header needs the active space's name
    // (already a prop) plus the provider-grouped models and the persisted choice.
    // The models are read through the shared store, so a write of the settings pane
    // is already reflected here.
    void refreshProviderModels();
    void loadSettings();
  });

  onUnmounted(() => {
    disposed = true;
    window.removeEventListener("focus", handleWindowFocus);
    if (unlistenAcpCatalog !== null) {
      unlistenAcpCatalog();
      unlistenAcpCatalog = null;
    }
  });

  return {
    settings,
    currentModelTarget,
    currentModelEntry,
    activeModelLabel,
    activeModelPair,
    imageInputUnsupported,
    isDark,
    modelId,
    providerId,
    modelName,
    modelSaving,
    modelDisabled,
    handleToggleTheme,
    handleSelectModel,
  };
}
