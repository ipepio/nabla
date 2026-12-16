<script lang="ts">
import { getPermissionMode, setPermissionMode } from "@/contracts/commands";
import { createPermissionMode } from "@/lib/permission-mode";

// Pi and ACP share this profile even when the composer remounts mid-write.
const permissions = createPermissionMode(getPermissionMode, setPermissionMode);
</script>

<script setup lang="ts">
import { computed, onMounted, onUnmounted, watch } from "vue";
import { TriangleAlertIcon } from "@lucide/vue";
import { Button } from "@/components/ui/button";
import { activeSessionId } from "@/lib/session-store";
import { t } from "@/lib/i18n";

const props = defineProps<{ provider: string }>();
const { mode, next, saving, refresh, cycle } = permissions;
const label = computed(() => mode.value === null
  ? t("chat.permissionMode.unknown") : t(`chat.permissionMode.${mode.value}`));
const hint = computed(() => mode.value === null
  ? t("chat.permissionMode.retry") : t(`chat.permissionMode.${mode.value}Hint`));
const switchLabel = computed(() => next.value === null ? hint.value :
  t("chat.permissionMode.switch", { mode: t(`chat.permissionMode.${next.value}`) }));

watch([activeSessionId, () => props.provider], refresh, { immediate: true });
onMounted(() => window.addEventListener("focus", refresh));
onUnmounted(() => window.removeEventListener("focus", refresh));
</script>

<template>
  <Button
    variant="outline"
    size="xs"
    class="min-w-0 shrink text-muted-foreground"
    :title="hint"
    :aria-label="switchLabel"
    :aria-busy="saving"
    :disabled="saving"
    data-slot="permission-mode"
    @click="cycle"
  >
    <TriangleAlertIcon v-if="mode === 'yolo' || mode === null" class="size-3 shrink-0" />
    <span class="truncate">{{ label }}</span>
  </Button>
</template>
