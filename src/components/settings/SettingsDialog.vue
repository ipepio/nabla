<script setup lang="ts">
import { defineAsyncComponent, ref, watch } from "vue";
import {
  AudioLinesIcon,
  BlocksIcon,
  BotIcon,
  BrainIcon,
  PlugIcon,
  SmartphoneIcon,
  SettingsIcon,
  SparklesIcon,
  TerminalIcon,
  XIcon,
} from "@lucide/vue";
import { Alert, AlertDescription } from "@/components/ui/alert";
import { Button } from "@/components/ui/button";
import { Dialog, DialogClose, DialogContent, DialogDescription, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { agentsConfigSaving } from "@/lib/agent-profiles";
import { useI18n } from "@/lib/i18n";

import GeneralSection from "./GeneralSection.vue";
import ProvidersSection from "./ProvidersSection.vue";
import { useSettingsForm } from "./use-settings-form";
import { useProviderSettings } from "./use-provider-settings";

const RemoteSection = defineAsyncComponent(() => import('./RemoteSection.vue'));
const McpSection = defineAsyncComponent(() => import("./McpSection.vue"));
const SubagentsSection = defineAsyncComponent(
  () => import("./SubagentsSection.vue"),
);
const MemorySection = defineAsyncComponent(
  () => import("./MemorySection.vue"),
);
const SkillsSection = defineAsyncComponent(
  () => import("./SkillsSection.vue"),
);
const VoiceSection = defineAsyncComponent(
  () => import("./VoiceSection.vue"),
);
const AcpSection = defineAsyncComponent(
  () => import("./AcpSection.vue"),
);

/** The dialog is open when the drawer's gear button says so. */
const open = defineModel<boolean>("open", { default: false });

/** S1 of `settings-dialog.md`: the sections the app can drive right now. */
const sections = [
  { id: "general", icon: SettingsIcon },
  { id: "providers", icon: PlugIcon },
  { id: "acp", icon: TerminalIcon },
  { id: "remote", icon: SmartphoneIcon },
  { id: "mcp", icon: BlocksIcon },
  { id: "subagents", icon: BotIcon },
  { id: "memory", icon: BrainIcon },
  { id: "skills", icon: SparklesIcon },
  { id: "voice", icon: AudioLinesIcon },
] as const;
type Section = (typeof sections)[number]["id"];
const section = ref<Section>("general");

const { t } = useI18n();
const form = useSettingsForm();
const { loading, configPath, error, saving, savedNotice, hasUnsavedDrafts, handleSaveAll, handleDiscardAll } = form;
const providers = useProviderSettings(form.settings, error, saving);

watch(open, (isOpen) => {
  if (!isOpen) return;
  section.value = "general";
  form.openForm();
  providers.openProviders();
}, { immediate: true });
</script>

<template>
  <Dialog v-model:open="open">
    <!-- The close control is the only header action (S4: the configuration-file
         action lives at the end of the General pane), so the default floating X
         is off. -->
    <DialogContent
      :show-close-button="false"
      class="flex max-h-[min(86vh,46rem)] w-full max-w-3xl flex-col gap-0 overflow-hidden rounded-2xl border border-border bg-card p-0 shadow-2xl sm:max-w-3xl"
    >
      <DialogHeader
        class="flex-row items-center justify-between gap-3 border-b border-border bg-card px-5 py-4"
      >
        <DialogTitle class="text-sm font-semibold text-foreground">
          {{ t("settings.title") }}
        </DialogTitle>
        <DialogClose as-child>
          <Button
            variant="ghost"
            size="icon-sm"
            class="text-muted-foreground hover:bg-accent hover:text-foreground"
            :aria-label="t('settings.close')"
          >
            <XIcon />
          </Button>
        </DialogClose>
      </DialogHeader>

      <div class="flex min-h-0 flex-1">
        <!-- S1: left navigation. Active item uses the drawer's accent tokens so
             it reads as the same kind of selected row as a workspace. -->
        <nav
          :aria-label="t('settings.sections')"
          class="flex w-48 shrink-0 flex-col gap-1 border-r border-sidebar-border bg-sidebar p-3"
        >
          <button
            v-for="item in sections"
            :key="item.id"
            type="button"
            :aria-current="section === item.id ? 'page' : undefined"
            :class="[
              'relative flex w-full items-center gap-2.5 rounded-lg border px-3 py-2 text-left text-xs outline-hidden transition-colors focus-visible:ring-2 focus-visible:ring-ring',
              section === item.id
                ? 'border-border bg-sidebar-accent font-semibold text-sidebar-accent-foreground before:absolute before:inset-y-2 before:-left-1.5 before:w-0.5 before:rounded-full before:bg-primary'
                : 'border-transparent text-muted-foreground hover:bg-secondary hover:text-foreground',
            ]"
            @click="section = item.id"
          >
            <component
              :is="item.icon"
              class="size-4 shrink-0"
              :class="section === item.id ? 'text-primary' : ''"
              aria-hidden="true"
            />
            {{ t(`settings.section.${item.id}`) }}
          </button>
        </nav>

        <!-- S1: the scrolling pane. -->
        <div class="min-h-0 flex-1 overflow-y-auto bg-card px-6 py-5">
          <div v-if="loading" class="py-6 text-xs text-muted-foreground">
            {{ t("settings.loading") }}
          </div>

          <!-- S3 of `settings-dialog.md`: General — appearance, chat, tools,
               web search, language and shortcuts, framed as clean cards. -->
          <GeneralSection v-else-if="section === 'general'" :form="form" />
          <ProvidersSection v-else-if="section === 'providers'" :controller="providers" />
          <!-- S1 of `tool-drawer-and-mcp.md`: the MCP pane, a sibling of
               Providers because servers and providers are two different things
               pi reads from two different files. It owns its own read/write
               cycle (list, add, remove, login/logout) and its own error line, so
               this component only decides that it is on screen. -->
          <div v-else-if="section === 'acp'" class="py-4">
            <AcpSection @signed-in="providers.handleSignedIn" />
          </div>

          <RemoteSection v-else-if="section === 'remote'" />
          <McpSection v-else-if="section === 'mcp'" />

          <!-- S2 of `agent-profiles.md`: the Subagents pane. Same arrangement as
               MCP — it owns its read, its draft and its one write — and it is a
               section rather than a block inside General because a profile is a
               stored definition, not a preference of the chat. -->
          <SubagentsSection v-else-if="section === 'subagents'" />

          <MemorySection v-else-if="section === 'memory'" />

          <SkillsSection v-else-if="section === 'skills'" />

          <VoiceSection v-else />

          <Alert v-if="error" variant="destructive" class="mt-4">
            <AlertDescription>{{ error }}</AlertDescription>
          </Alert>
        </div>
      </div>

      <!-- Persistent modal footer across all sections: status on the left,
           Discard (when dirty) and Save on the right. -->
      <div
        class="flex flex-wrap items-center justify-between gap-3 border-t border-border bg-sidebar px-5 py-3"
      >
        <p class="min-w-0 truncate text-xs text-muted-foreground">
          <template v-if="saving || agentsConfigSaving">
            {{ t("settings.subagents.saving") }}
          </template>
          <template v-else-if="hasUnsavedDrafts">
            <span class="text-warning">{{ t("settings.subagents.dirty") }}</span>
          </template>
          <template v-else-if="savedNotice">
            <span class="text-primary">{{ t("settings.subagents.saved") }}</span>
          </template>
          <span v-else-if="configPath" class="font-mono text-[10.5px]">
            {{ configPath }}
          </span>
        </p>

        <div class="flex shrink-0 items-center gap-2">
          <Button
            v-if="hasUnsavedDrafts"
            type="button"
            variant="ghost"
            size="sm"
            class="text-xs text-muted-foreground hover:text-foreground"
            :disabled="saving || agentsConfigSaving"
            @click="handleDiscardAll"
          >
            {{ t("settings.subagents.discard") }}
          </Button>
          <Button
            type="button"
            size="sm"
            class="rounded-lg bg-primary px-4 text-xs font-semibold text-primary-foreground hover:bg-primary/90"
            :disabled="loading || saving || agentsConfigSaving"
            @click="handleSaveAll"
          >
            {{
              saving || agentsConfigSaving
                ? t("settings.subagents.saving")
                : t("settings.subagents.save")
            }}
          </Button>
        </div>
      </div>

      <DialogDescription class="sr-only">
        {{ t("settings.description") }}
      </DialogDescription>
    </DialogContent>
  </Dialog>
</template>
