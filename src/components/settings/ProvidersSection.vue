<script setup lang="ts">
import { defineAsyncComponent } from "vue";
import { CheckIcon, PlusIcon } from "@lucide/vue";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogClose,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { Separator } from "@/components/ui/separator";
import { useI18n } from "@/lib/i18n";

import type { useProviderSettings } from './use-provider-settings';

const AccountsSection = defineAsyncComponent(() => import("./AccountsSection.vue"));
const ProviderForm = defineAsyncComponent(() => import("./ProviderForm.vue"));
const ProviderModelsEditor = defineAsyncComponent(
  () => import("./ProviderModelsEditor.vue"),
);
const ProviderUsageEditor = defineAsyncComponent(
  () => import("./ProviderUsageEditor.vue"),
);

const { t } = useI18n();
const props = defineProps<{ controller: ReturnType<typeof useProviderSettings> }>();
const {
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
} = props.controller;
</script>

<template>
  <div class="space-y-6 py-4">
    <template v-if="providerLoginEnabled">
      <AccountsSection
        :configured="configuredProviderIds"
        @signed-in="handleSignedIn"
      />
      <Separator />
    </template>

    <section class="space-y-2">
      <div class="min-w-0">
        <h3 class="text-sm font-medium">
          {{ t("settings.providers.title") }}
        </h3>
        <p class="mt-0.5 text-xs text-muted-foreground">
          {{ t("settings.providers.description") }}
        </p>
      </div>

      <!-- S1: the name, url and state are one activate control; the row's
           other actions are siblings of it (a button inside a button is
           invalid HTML). The active row is marked by the accent fill, not
           by a rule: this pane rules only between its major blocks
           (accounts | providers). -->
      <ul v-if="providers.length" class="space-y-0.5">
        <li
          v-for="entry in providers"
          :key="entry.id"
          :class="[
            'rounded-md transition-colors',
            entry.id === activeProvider
              ? 'bg-sidebar-accent text-sidebar-accent-foreground'
              : 'hover:bg-muted',
          ]"
        >
          <div class="flex items-center gap-1 px-2 py-1.5">
            <button
              type="button"
              :aria-pressed="entry.id === activeProvider"
              :disabled="saving || removing"
              class="min-w-0 flex-1 rounded-sm text-left outline-hidden focus-visible:ring-2 focus-visible:ring-ring disabled:opacity-50"
              @click="handleProviderActivate(entry.id)"
            >
              <span class="flex items-center justify-between gap-2">
                <span class="flex min-w-0 items-baseline gap-2">
                  <span class="min-w-0 truncate text-sm font-medium">
                    {{ entry.name }}
                  </span>
                  <span
                    class="min-w-0 truncate font-mono text-xs text-muted-foreground"
                  >
                    {{ entry.id }}
                  </span>
                </span>
                <CheckIcon
                  v-if="entry.id === activeProvider"
                  class="size-4 shrink-0"
                  aria-hidden="true"
                />
              </span>
              <span
                class="mt-0.5 flex items-center justify-between gap-2 text-xs text-muted-foreground"
              >
                <span class="min-w-0 truncate" :title="entry.baseUrl">
                  {{ entry.baseUrl }}
                </span>
                <span class="shrink-0">
                  {{
                    t("settings.providers.models", {
                      count: modelCountOf(entry.id, entry.modelCount),
                    })
                  }}
                  ·
                  {{
                    entry.hasApiKey
                      ? t("settings.providers.keySet")
                      : t("settings.providers.noKey")
                  }}
                </span>
              </span>
            </button>

            <!-- S4 of `providers-pane-refinements.md`: the models of
                 this provider and its details live in one dialog, opened
                 from here. One dialog at a time. -->
            <Button
              type="button"
              variant="ghost"
              size="sm"
              :disabled="removing"
              @click="openEditor(entry)"
            >
              {{ t("settings.providers.edit") }}
            </Button>
            <!-- S4: the api-key action of this row. -->
            <Button
              type="button"
              variant="ghost"
              size="sm"
              :aria-expanded="keyTarget === entry.id"
              :disabled="removing"
              @click="toggleKeyEditor(entry)"
            >
              {{ t("settings.providers.apiKey") }}
            </Button>
            <!-- S1/S3: removal, behind the pane's confirmation dialog. -->
            <Button
              type="button"
              variant="ghost"
              size="sm"
              :disabled="removing"
              @click="requestRemove(entry)"
            >
              {{ t("settings.providers.remove") }}
            </Button>
          </div>

          <!-- S4: the key is typed here and never prefilled — Rust has
               no copy to send back, so the field always starts empty. -->
          <form
            v-if="keyTarget === entry.id"
            class="flex flex-wrap items-center gap-2 px-2 pb-2"
            @submit.prevent="handleSaveKey"
          >
            <Input
              v-model="keyDraft"
              type="password"
              autocomplete="new-password"
              spellcheck="false"
              class="h-8 min-w-0 flex-1 text-sm"
              :aria-label="
                t('settings.providers.apiKey.label', { id: entry.id })
              "
              :placeholder="t('settings.providers.apiKey.placeholder')"
            />
            <Button
              type="submit"
              size="sm"
              :disabled="!keyDraft.trim() || savingKey"
            >
              {{
                savingKey
                  ? t("settings.providers.apiKey.saving")
                  : t("settings.providers.apiKey.save")
              }}
            </Button>
            <Button
              type="button"
              variant="ghost"
              size="sm"
              :disabled="savingKey"
              @click="closeKeyEditor"
            >
              {{ t("common.cancel") }}
            </Button>
            <p class="w-full text-xs text-muted-foreground">
              {{ t("settings.providers.apiKey.description") }}
            </p>
          </form>
        </li>
      </ul>
      <p
        v-if="!providers.length && !catalogOnlyRows.length"
        class="text-xs text-muted-foreground"
      >
        {{ t("settings.providers.empty") }}
      </p>

      <!-- Providers pi's catalogue lists and `models.json` does not: a
           subscription signed in from the accounts block above. There is
           no configured entry of theirs to activate, key or remove, so
           the row offers the one action that reads them — Edit. They are
           separated from the list above by the row's own label, not by a
           second rule. -->
      <ul v-if="catalogOnlyRows.length" class="space-y-0.5">
        <li
          v-for="row in catalogOnlyRows"
          :key="row.id"
          :class="[
            'rounded-md transition-colors',
            row.id === activeProvider
              ? 'bg-sidebar-accent text-sidebar-accent-foreground'
              : 'hover:bg-muted',
          ]"
        >
          <div class="flex items-center gap-1 px-2 py-1.5">
            <button
              type="button"
              :aria-pressed="row.id === activeProvider"
              :disabled="saving || removing"
              class="min-w-0 flex-1 rounded-sm text-left outline-hidden focus-visible:ring-2 focus-visible:ring-ring disabled:opacity-50"
              @click="handleProviderActivate(row.id)"
            >
              <span class="flex items-center justify-between gap-2">
                <span class="flex min-w-0 items-baseline gap-2">
                  <span class="min-w-0 truncate text-sm font-medium">
                    {{ row.name }}
                  </span>
                  <span
                    class="min-w-0 truncate font-mono text-xs text-muted-foreground"
                  >
                    {{ row.id }}
                  </span>
                </span>
                <CheckIcon
                  v-if="row.id === activeProvider"
                  class="size-4 shrink-0"
                  aria-hidden="true"
                />
              </span>
              <span
                class="mt-0.5 flex items-center justify-between gap-2 text-xs text-muted-foreground"
              >
                <span class="min-w-0 truncate">
                  {{ t("settings.providers.catalog") }}
                </span>
                <span class="shrink-0">
                  {{
                    t("settings.providers.models", {
                      count: row.modelCount,
                    })
                  }}
                </span>
              </span>
            </button>

            <!-- The models of this provider, read-only: pi owns the
                 catalogue they come from. -->
            <Button
              type="button"
              variant="ghost"
              size="sm"
              :disabled="removing"
              @click="openEditor(row)"
            >
              {{ t("settings.providers.edit") }}
            </Button>
          </div>
        </li>
      </ul>

      <!-- Informational line after a removal: nothing failed, so it is
           not rendered as an error. -->
      <p v-if="warning" class="text-xs text-muted-foreground">
        {{ warning }}
      </p>
    </section>

    <!-- S5: this whole block is ON unless the build sets
         VITE_ENABLE_CUSTOM_PROVIDERS to `0`/`false`/`off`; with the flag
         off there is nothing to click and nothing to explain. It adds a
         provider to the list above, so it sits inside this block without
         a rule of its own. -->
    <template v-if="customProvidersEnabled">
      <section class="space-y-3">
        <Button
          v-if="!showProviderForm"
          type="button"
          variant="outline"
          size="sm"
          @click="showProviderForm = true"
        >
          <PlusIcon data-icon="inline-start" />
          {{ t("settings.providers.custom.title") }}
        </Button>
        <ProviderForm
          v-else
          @saved="handleProviderSaved"
          @cancel="showProviderForm = false"
        />
      </section>
    </template>

    <!-- S4 of `providers-pane-refinements.md`: the edit dialog of one
         provider — its details (read-only: they belong to the file) and
         the editor of its models. `Dialog` handles focus, Escape and the
         focus trap, so the surface is keyboard reachable; the target is
         resolved from the pane's list, so a refreshed model count shows
         up here without reopening the dialog. -->
    <Dialog v-model:open="editOpen">
      <DialogContent
        v-if="editTarget"
        class="max-h-[min(85vh,44rem)] overflow-y-auto sm:max-w-xl"
      >
        <DialogHeader>
          <DialogTitle>
            {{ t("settings.providers.edit.title", { name: editTarget.name }) }}
          </DialogTitle>
          <DialogDescription>
            {{ t("settings.providers.edit.description") }}
          </DialogDescription>
        </DialogHeader>

        <dl class="grid gap-1.5 text-xs">
          <div class="flex gap-3">
            <dt class="w-24 shrink-0 text-muted-foreground">
              {{ t("settings.providers.edit.id") }}
            </dt>
            <dd class="min-w-0 truncate font-mono">{{ editTarget.id }}</dd>
          </div>
          <div v-if="editTarget.baseUrl !== null" class="flex gap-3">
            <dt class="w-24 shrink-0 text-muted-foreground">
              {{ t("settings.providers.edit.baseUrl") }}
            </dt>
            <dd
              class="min-w-0 truncate font-mono"
              :title="editTarget.baseUrl"
            >
              {{ editTarget.baseUrl }}
            </dd>
          </div>
          <div class="flex gap-3">
            <dt class="w-24 shrink-0 text-muted-foreground">
              {{ t("settings.providers.edit.models") }}
            </dt>
            <dd>{{ editTarget.modelCount }}</dd>
          </div>
        </dl>

        <Separator />

        <ProviderModelsEditor
          :provider="editTarget"
          :catalog-only="editTarget.catalogOnly"
          :refresh="editorRefresh"
          @changed="handleModelsChanged"
        />

        <Separator />

        <ProviderUsageEditor
          :provider-id="editTarget.id"
          :provider-name="editTarget.name"
          :base-url="editTarget.baseUrl"
        />

        <DialogFooter>
          <DialogClose as-child>
            <Button variant="outline">
              {{ t("common.close") }}
            </Button>
          </DialogClose>
        </DialogFooter>
      </DialogContent>
    </Dialog>

    <!-- S1/S3: one confirmation dialog for the whole list, the same
         pattern the session rows use: the trigger only says which
         provider it is about. -->
    <Dialog v-model:open="removalOpen">
      <DialogContent>
        <DialogHeader>
          <DialogTitle>
            {{ t("settings.providers.remove.title") }}
          </DialogTitle>
          <DialogDescription>
            {{
              t("settings.providers.remove.description", {
                id: pendingRemoval?.id ?? "",
              })
            }}
          </DialogDescription>
        </DialogHeader>
        <DialogFooter>
          <DialogClose as-child>
            <Button variant="outline">
              {{ t("common.cancel") }}
            </Button>
          </DialogClose>
          <Button
            variant="destructive"
            :disabled="removing"
            @click="confirmRemove"
          >
            {{ t("settings.providers.remove") }}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  </div>
</template>
