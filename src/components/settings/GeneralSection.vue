<script setup lang="ts">
import { type Ref } from "vue";
import { ExternalLinkIcon, MonitorIcon, MoonIcon, SunIcon } from "@lucide/vue";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";
import {
  preferenceDraftCommit,
  setWebSearchCredentials,
  setWebSearchEnabled,
  setWebSearchInstance,
  webSearchCredentials,
  webSearchEnabled,
  webSearchInstance,
} from "@/lib/preferences";
import { useI18n, type Locale, type MessageKey } from "@/lib/i18n";
import { detectPlatform, zoomShortcutLabels } from "@/lib/zoom";
import type { ThemeMode } from "@/lib/theme";

import ChatPreferencesSection from './ChatPreferencesSection.vue';
import NotificationSection from './NotificationSection.vue';
import SettingsSwitch from './SettingsSwitch.vue';
import ToolPreferencesSection from './ToolPreferencesSection.vue';
import type { useSettingsForm } from './use-settings-form';

const { t } = useI18n();
const props = defineProps<{ form: ReturnType<typeof useSettingsForm> }>();
const {
  mode, locale, saving, opening, webSearchInstanceDraft, webSearchCredentialsDraft,
  handleThemeChange, handleLanguageChange, handleOpenConfigFile,
 } = props.form;

/** S3: the three modes, each with the icon its card shows. */
const THEME_OPTIONS: {
  mode: ThemeMode;
  labelKey: MessageKey;
  icon: typeof SunIcon;
}[] = [
  {
    mode: "light",
    labelKey: "settings.general.appearance.light",
    icon: SunIcon,
  },
  { mode: "dark", labelKey: "settings.general.appearance.dark", icon: MoonIcon },
  {
    mode: "system",
    labelKey: "settings.general.appearance.system",
    icon: MonitorIcon,
  },
];

/**
 * S2: the locales the selector offers. The label is each language's own name, so
 * someone who cannot read the current interface language still finds their own.
 */
const LANGUAGE_OPTIONS: { value: Locale; labelKey: MessageKey }[] = [
  { value: "en", labelKey: "settings.general.language.english" },
  { value: "es", labelKey: "settings.general.language.spanish" },
];

/**
 * The zoom chords this build listens to, labelled for the platform it runs on.
 *
 * Read-only on purpose: a chord is not a preference yet, and `src/lib/zoom.ts`
 * owns both the listener and these labels, so this list cannot describe a key the
 * app ignores. The platform is read once, exactly as `App.vue` reads it.
 */
const SHORTCUT_PLATFORM = detectPlatform(navigator.userAgent, navigator.platform);
const SHORTCUT_MOD = SHORTCUT_PLATFORM === "mac" ? "⌘" : "Ctrl+";
const ZOOM_SHORTCUT_LABELS = zoomShortcutLabels(SHORTCUT_PLATFORM);
const SHORTCUT_ROWS: { labelKey: MessageKey; keys: string }[] = [
  {
    labelKey: "settings.general.shortcuts.search",
    keys: `${SHORTCUT_MOD}K`,
  },
  {
    labelKey: "settings.general.shortcuts.newSession",
    keys: `${SHORTCUT_MOD}N`,
  },
  {
    labelKey: "settings.general.shortcuts.toggleTools",
    keys: `${SHORTCUT_MOD}.`,
  },
  {
    labelKey: "settings.general.shortcuts.openSettings",
    keys: `${SHORTCUT_MOD},`,
  },
  {
    labelKey: "settings.general.shortcuts.saveDocument",
    keys: `${SHORTCUT_MOD}S`,
  },
  {
    labelKey: "settings.general.shortcuts.zoomIn",
    keys: ZOOM_SHORTCUT_LABELS.in,
  },
  {
    labelKey: "settings.general.shortcuts.zoomOut",
    keys: ZOOM_SHORTCUT_LABELS.out,
  },
  {
    labelKey: "settings.general.shortcuts.zoomReset",
    keys: ZOOM_SHORTCUT_LABELS.reset,
  },
];

/**
 * S3 of `web-search.md`: the agent's web search switch. The Rust default is off,
 * and the pane says what the toggle does — the query leaves the machine for the
 * instance.
 */
function handleWebSearchToggle(next: boolean) {
  void setWebSearchEnabled(next);
}

/**
 * S3: one text draft of this pane, committed on blur or Enter.
 *
 * `preferenceDraftCommit` answers what the draft is worth (trimmed) or `null` when
 * the file already holds it, so a commit that changes nothing writes nothing. The
 * field is then left showing what was stored: the trimmed value the human meant,
 * never the stray spaces they did not. The write is fire-and-forget like every
 * other preference in this dialog — the shared setter updates the live value first
 * and persists behind it, and a failed write leaves the field as typed.
 */
function commitTextDraft(
  draft: Ref<string>,
  stored: Ref<string>,
  write: (next: string) => Promise<void>,
): void {
  const next = preferenceDraftCommit(draft.value, stored.value);
  if (next === null) {
    draft.value = stored.value;
    return;
  }
  void write(next).then(() => {
    draft.value = stored.value;
  });
}

/** S3: the instance url, written when the field is committed (blur or Enter). */
function commitWebSearchInstance() {
  commitTextDraft(
    webSearchInstanceDraft,
    webSearchInstance,
    setWebSearchInstance,
  );
}

/**
 * The credential, same commit rule as the instance. The field is a password
 * input and starts from the stored value, because a human re-editing a token needs
 * to see what is there to correct it; it is their own file.
 */
function commitWebSearchCredentials() {
  commitTextDraft(
    webSearchCredentialsDraft,
    webSearchCredentials,
    setWebSearchCredentials,
  );
}
</script>

<template>
  <div class="space-y-4">
    <section class="rounded-xl border border-border bg-secondary/40 p-4">
      <div class="flex flex-wrap items-center justify-between gap-4">
        <div class="min-w-0">
          <h3 class="text-xs font-semibold text-foreground">
            {{ t("settings.general.appearance") }}
          </h3>
          <p class="mt-0.5 text-[11px] text-muted-foreground">
            {{ t("settings.general.appearance.description") }}
          </p>
        </div>
        <div class="flex gap-1.5">
          <button
            v-for="option in THEME_OPTIONS"
            :key="option.mode"
            type="button"
            :aria-pressed="mode === option.mode"
            :disabled="saving"
            :class="[
              'flex w-16 flex-col items-center gap-1 rounded-lg border py-2 text-[11px] outline-hidden transition-colors focus-visible:ring-2 focus-visible:ring-ring disabled:opacity-50',
              mode === option.mode
                ? 'border-primary/45 bg-primary/10 font-semibold text-primary'
                : 'border-border bg-card text-muted-foreground hover:bg-accent hover:text-foreground',
            ]"
            @click="handleThemeChange(option.mode)"
          >
            <component :is="option.icon" class="size-3.5" aria-hidden="true" />
            {{ t(option.labelKey) }}
          </button>
        </div>
      </div>
    </section>

    <ChatPreferencesSection :form="form" />
    <ToolPreferencesSection />
    <NotificationSection :form="form" />
    <!-- S3 of `web-search.md`: the agent's web search. -->
    <section class="space-y-3 rounded-xl border border-border bg-secondary/40 p-4">
      <div class="min-w-0">
        <h3 class="text-xs font-semibold text-foreground">
          {{ t("settings.general.webSearch") }}
        </h3>
        <p class="mt-0.5 text-[11px] text-muted-foreground">
          {{ t("settings.general.webSearch.description") }}
        </p>
      </div>

      <div class="flex items-start justify-between gap-4">
        <div class="min-w-0">
          <p class="text-xs font-medium text-foreground">
            {{ t("settings.general.webSearch.enable") }}
          </p>
          <p class="mt-0.5 text-[11px] text-muted-foreground">
            {{ t("settings.general.webSearch.enable.description") }}
          </p>
        </div>
        <SettingsSwitch
          class="mt-0.5"
          :label="t('settings.general.webSearch.enable')"
          :checked="webSearchEnabled"
          @update:checked="handleWebSearchToggle"
        />
      </div>

      <div class="space-y-1.5">
        <label
          class="text-xs font-medium text-foreground"
          for="settings-web-search-instance"
        >
          {{ t("settings.general.webSearch.instance") }}
        </label>
        <Input
          id="settings-web-search-instance"
          v-model="webSearchInstanceDraft"
          type="text"
          inputmode="url"
          autocomplete="off"
          spellcheck="false"
          class="h-8 bg-card text-xs"
          :placeholder="
            t('settings.general.webSearch.instance.placeholder')
          "
          :aria-label="t('settings.general.webSearch.instance')"
          @change="commitWebSearchInstance"
          @keydown.enter="commitWebSearchInstance"
        />
        <p class="text-[11px] text-muted-foreground">
          {{ t("settings.general.webSearch.instance.hint") }}
        </p>
      </div>

      <div class="space-y-1.5">
        <label
          class="text-xs font-medium text-foreground"
          for="settings-web-search-credentials"
        >
          {{ t("settings.general.webSearch.credentials") }}
        </label>
        <Input
          id="settings-web-search-credentials"
          v-model="webSearchCredentialsDraft"
          type="password"
          autocomplete="off"
          spellcheck="false"
          class="h-8 bg-card text-xs"
          :placeholder="
            t('settings.general.webSearch.credentials.placeholder')
          "
          :aria-label="t('settings.general.webSearch.credentials')"
          @change="commitWebSearchCredentials"
          @keydown.enter="commitWebSearchCredentials"
        />
        <p class="text-[11px] text-muted-foreground">
          {{ t("settings.general.webSearch.credentials.hint") }}
        </p>
      </div>
    </section>

    <section class="rounded-xl border border-border bg-secondary/40 p-4">
      <div class="flex flex-wrap items-center justify-between gap-4">
        <div class="min-w-0">
          <h3 class="text-xs font-semibold text-foreground">
            {{ t("settings.general.language") }}
          </h3>
          <p class="mt-0.5 text-[11px] text-muted-foreground">
            {{ t("settings.general.language.description") }}
          </p>
        </div>
        <Select
          :model-value="locale"
          :disabled="saving"
          @update:model-value="handleLanguageChange(String($event))"
        >
          <SelectTrigger
            class="w-40 bg-card text-xs"
            :aria-label="t('settings.general.language')"
          >
            <SelectValue
              :placeholder="t('settings.general.language.selectPlaceholder')"
            />
          </SelectTrigger>
          <SelectContent>
            <SelectItem
              v-for="option in LANGUAGE_OPTIONS"
              :key="option.value"
              :value="option.value"
            >
              {{ t(option.labelKey) }}
            </SelectItem>
          </SelectContent>
        </Select>
      </div>
    </section>

    <section class="space-y-2.5 rounded-xl border border-border bg-secondary/40 p-4">
      <div>
        <h3 class="text-xs font-semibold text-foreground">
          {{ t("settings.general.shortcuts") }}
        </h3>
        <p class="mt-0.5 text-[11px] text-muted-foreground">
          {{ t("settings.general.shortcuts.description") }}
        </p>
      </div>
      <ul class="divide-y divide-sidebar-border rounded-lg border border-border bg-card">
        <li
          v-for="row in SHORTCUT_ROWS"
          :key="row.labelKey"
          class="flex items-center justify-between gap-4 px-3 py-2"
        >
          <span class="text-xs text-foreground">{{ t(row.labelKey) }}</span>
          <kbd
            class="rounded border border-border bg-secondary px-1.5 py-0.5 font-mono text-[10px] font-medium text-muted-foreground"
          >{{ row.keys }}</kbd>
        </li>
      </ul>
      <p class="text-[11px] text-muted-foreground">
        {{ t("settings.general.shortcuts.zoomScope") }}
      </p>
    </section>

    <!-- S4: the only configuration-file action, at the end of the pane. -->
    <div class="flex justify-end">
      <Button
        variant="outline"
        size="sm"
        class="rounded-lg border-border bg-card text-xs hover:border-primary/40 hover:text-primary"
        :disabled="opening"
        @click="handleOpenConfigFile"
      >
        <ExternalLinkIcon data-icon="inline-start" />
        {{ t("settings.general.configurationFile.open") }}
      </Button>
    </div>
  </div>
</template>
