<script setup lang="ts">
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select";
import {
  BROWSER_SEARCH_ENGINES,
  browserSearchEngine,
  isToolEnabled,
  setBrowserSearchEngine,
  setToolEnabled,
  type ToolPreferenceId,
} from "@/lib/preferences";
import { useI18n, type MessageKey } from "@/lib/i18n";
import SettingsSwitch from "./SettingsSwitch.vue";

const { t } = useI18n();

/**
 * S5 of `tool-drawer-and-mcp.md`: the drawer switches, in the order the pane
 * lists them. Files and Changes are read-only views; Terminal and Browser run
 * code, so each of those two carries the warning shown while it is on. Browser
 * has no tab yet (F3), and the switch is still offered because the preference is
 * what F3 will read — the description says so instead of pretending otherwise.
 */
const TOOL_SWITCHES: {
  id: ToolPreferenceId;
  labelKey: MessageKey;
  descriptionKey: MessageKey;
  warningKey?: MessageKey;
}[] = [
  {
    id: "files",
    labelKey: "settings.general.tools.files",
    descriptionKey: "settings.general.tools.files.description",
  },
  {
    id: "changes",
    labelKey: "settings.general.tools.changes",
    descriptionKey: "settings.general.tools.changes.description",
  },
  {
    id: "document",
    labelKey: "settings.general.tools.document",
    descriptionKey: "settings.general.tools.document.description",
  },
  {
    id: "terminal",
    labelKey: "settings.general.tools.terminal",
    descriptionKey: "settings.general.tools.terminal.description",
    warningKey: "settings.general.tools.terminal.warning",
  },
  {
    id: "browser",
    labelKey: "settings.general.tools.browser",
    descriptionKey: "settings.general.tools.browser.description",
    warningKey: "settings.general.tools.browser.warning",
  },
];

/**
 * S5: one switch, one write. The shared setter updates the live list first — the
 * open drawer gains or drops the tab immediately — and persists the normalized
 * list through the same read-merge-save path as every other preference.
 */
function handleToolToggle(id: ToolPreferenceId, next: boolean) {
  void setToolEnabled(id, next);
}
</script>

<template>
  <!-- S5 of `tool-drawer-and-mcp.md`: the drawer's tools. -->
  <section class="space-y-3 rounded-xl border border-border bg-secondary/40 p-4">
    <div class="min-w-0">
      <h3 class="text-xs font-semibold text-foreground">
        {{ t("settings.general.tools") }}
      </h3>
      <p class="mt-0.5 text-[11px] text-muted-foreground">
        {{ t("settings.general.tools.description") }}
      </p>
    </div>

    <div class="divide-y divide-sidebar-border">
      <div
        v-for="tool in TOOL_SWITCHES"
        :key="tool.id"
        class="flex items-start justify-between gap-4 py-2.5 first:pt-0 last:pb-0"
      >
        <div class="min-w-0">
          <p class="text-xs font-medium text-foreground">
            {{ t(tool.labelKey) }}
          </p>
          <p class="mt-0.5 text-[11px] text-muted-foreground">
            {{ t(tool.descriptionKey) }}
          </p>
          <p
            v-if="tool.warningKey && isToolEnabled(tool.id)"
            class="mt-1 text-[11px] text-warning"
          >
            {{ t(tool.warningKey) }}
          </p>
        </div>
        <SettingsSwitch
          class="mt-0.5"
          :label="t(tool.labelKey)"
          :checked="isToolEnabled(tool.id)"
          @update:checked="handleToolToggle(tool.id, $event)"
        />
      </div>
    </div>

    <div
      v-if="isToolEnabled('browser')"
      class="flex items-center justify-between gap-4 border-t border-sidebar-border pt-3"
    >
      <div class="min-w-0">
        <div class="text-xs font-medium text-foreground">
          Browser search engine
        </div>
        <p class="mt-0.5 text-[11px] text-muted-foreground">
          Used when typing search terms instead of a URL in the embedded browser bar.
        </p>
      </div>
      <Select
        :model-value="browserSearchEngine"
        @update:model-value="void setBrowserSearchEngine(String($event))"
      >
        <SelectTrigger class="h-8 w-44 shrink-0 text-xs">
          <SelectValue />
        </SelectTrigger>
        <SelectContent>
          <SelectItem
            v-for="engine in BROWSER_SEARCH_ENGINES"
            :key="engine.id"
            :value="engine.id"
          >
            {{ engine.label }}
          </SelectItem>
        </SelectContent>
      </Select>
    </div>
  </section>

</template>
