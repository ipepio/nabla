<script setup lang="ts">
import { notificationPreferences, setNotificationPreferences } from "@/lib/preferences";
import { ensureNotificationPermission } from "@/lib/notifications";
import { useI18n } from "@/lib/i18n";

import SettingsSwitch from "./SettingsSwitch.vue";
import type { useSettingsForm } from './use-settings-form';

const { t } = useI18n();
const props = defineProps<{ form: ReturnType<typeof useSettingsForm> }>();
const { notificationPermission } = props.form;

async function handleNotificationsMasterToggle(next: boolean): Promise<void> {
  if (next) {
    const granted = await ensureNotificationPermission();
    notificationPermission.value = granted ? "granted" : "denied";
    if (!granted) {
      await setNotificationPreferences({ enabled: false });
      return;
    }
    const prefs = notificationPreferences.value;
    const anyTrigger =
      prefs.onTurnFinish || prefs.onQuestion || prefs.onSubagentFinish;
    await setNotificationPreferences({
      enabled: true,
      // When turning notifications on for the first time, pre-select useful defaults
      // so the human immediately sees what will notify them and can toggle each one.
      ...(anyTrigger
        ? {}
        : { onTurnFinish: true, onQuestion: true, onSubagentFinish: false }),
    });
    return;
  }
  await setNotificationPreferences({ enabled: false });
}

function handleNotificationTriggerToggle(
  field: "onTurnFinish" | "onQuestion" | "onSubagentFinish",
  next: boolean,
): void {
  void setNotificationPreferences({ [field]: next });
}
</script>

<template>
  <!-- Configurable OS notifications (opt-in, per-event triggers). -->
  <section class="space-y-3 rounded-xl border border-border bg-secondary/40 p-4">
    <div class="flex items-start justify-between gap-4">
      <div class="min-w-0">
        <div class="flex items-center gap-2">
          <h3 class="text-xs font-semibold text-foreground">
            {{ t("settings.general.notifications") }}
          </h3>
          <span
            v-if="notificationPermission === 'granted'"
            class="rounded-full border border-primary/30 bg-primary/10 px-2 py-0.5 text-[10px] font-medium text-primary"
          >
            {{ t("settings.general.notifications.permissionGranted") }}
          </span>
          <span
            v-else-if="notificationPermission === 'denied'"
            class="rounded-full border border-destructive/30 bg-destructive/10 px-2 py-0.5 text-[10px] font-medium text-destructive"
          >
            {{ t("settings.general.notifications.permissionDenied") }}
          </span>
        </div>
        <p class="mt-0.5 text-[11px] text-muted-foreground">
          {{ t("settings.general.notifications.description") }}
        </p>
      </div>
      <SettingsSwitch
        class="mt-0.5"
        :label="t('settings.general.notifications')"
        :checked="notificationPreferences.enabled"
        @update:checked="void handleNotificationsMasterToggle($event)"
      />
    </div>

    <div
      v-if="notificationPreferences.enabled"
      class="divide-y divide-sidebar-border border-t border-sidebar-border pt-2"
    >
      <div class="flex items-start justify-between gap-4 py-2 first:pt-0 last:pb-0">
        <div class="min-w-0">
          <p class="text-xs font-medium text-foreground">
            {{ t("settings.general.notifications.onTurnFinish") }}
          </p>
          <p class="mt-0.5 text-[11px] text-muted-foreground">
            {{ t("settings.general.notifications.onTurnFinish.description") }}
          </p>
        </div>
        <SettingsSwitch
          class="mt-0.5"
          :label="t('settings.general.notifications.onTurnFinish')"
          :checked="notificationPreferences.onTurnFinish"
          @update:checked="handleNotificationTriggerToggle('onTurnFinish', $event)"
        />
      </div>

      <div class="flex items-start justify-between gap-4 py-2 first:pt-0 last:pb-0">
        <div class="min-w-0">
          <p class="text-xs font-medium text-foreground">
            {{ t("settings.general.notifications.onQuestion") }}
          </p>
          <p class="mt-0.5 text-[11px] text-muted-foreground">
            {{ t("settings.general.notifications.onQuestion.description") }}
          </p>
        </div>
        <SettingsSwitch
          class="mt-0.5"
          :label="t('settings.general.notifications.onQuestion')"
          :checked="notificationPreferences.onQuestion"
          @update:checked="handleNotificationTriggerToggle('onQuestion', $event)"
        />
      </div>

      <div class="flex items-start justify-between gap-4 py-2 first:pt-0 last:pb-0">
        <div class="min-w-0">
          <p class="text-xs font-medium text-foreground">
            {{ t("settings.general.notifications.onSubagentFinish") }}
          </p>
          <p class="mt-0.5 text-[11px] text-muted-foreground">
            {{ t("settings.general.notifications.onSubagentFinish.description") }}
          </p>
        </div>
        <SettingsSwitch
          class="mt-0.5"
          :label="t('settings.general.notifications.onSubagentFinish')"
          :checked="notificationPreferences.onSubagentFinish"
          @update:checked="handleNotificationTriggerToggle('onSubagentFinish', $event)"
        />
      </div>
    </div>
  </section>

</template>
