<script setup lang="ts">
import { computed, onMounted, ref } from "vue";
import { Alert, AlertDescription } from "@/components/ui/alert";
import SettingsSwitch from "@/components/settings/SettingsSwitch.vue";
import { commandErrorMessage, getTaskDesktop, setTaskDesktop } from "@/contracts/commands";
import { useI18n, type Locale } from "@/lib/i18n";

type DesktopState = Awaited<ReturnType<typeof getTaskDesktop>>;

const COPY = {
  en: {
    title: "Desktop background",
    subtitle: "Opt-in controls for scheduled tasks. Quit always stops work; tasks do not run while powered off.",
    resident: "Keep running in system tray",
    residentHint: "Closing the window hides Nabla to the tray. Use Quit in the tray menu to stop.",
    login: "Launch at login",
    loginHint: "Start Nabla when you sign in (Linux XDG autostart, this profile only).",
    loginUnsupported: "Unavailable on this platform (Linux desktops only).",
  },
  es: {
    title: "Segundo plano",
    subtitle: "Controles opcionales para tareas programadas. Salir siempre detiene el trabajo; no corre con el equipo apagado.",
    resident: "Mantener en la bandeja del sistema",
    residentHint: "Cerrar la ventana oculta Nabla en la bandeja. Usa Salir en el menú de la bandeja para detenerlo.",
    login: "Iniciar al abrir sesión",
    loginHint: "Abre Nabla al iniciar sesión (autostart XDG de Linux, solo este perfil).",
    loginUnsupported: "No disponible en esta plataforma (solo escritorios Linux).",
  },
} as const satisfies Record<Locale, Record<string, string>>;

const { locale } = useI18n();
const copy = computed(() => COPY[locale.value]);
const state = ref<DesktopState>({ resident: false, login: false, loginSupported: false });
const loading = ref(true);
const saving = ref(false);
const error = ref<string | null>(null);

async function run(action: () => Promise<DesktopState>, busy: typeof loading): Promise<void> {
  busy.value = true;
  error.value = null;
  try {
    state.value = await action();
  } catch (err: unknown) {
    error.value = commandErrorMessage(err);
  } finally {
    busy.value = false;
  }
}

const apply = (resident: boolean, login: boolean): void => {
  if (!loading.value && !saving.value) void run(() => setTaskDesktop(resident, login), saving);
};

const rows = computed(() => [
  {
    id: "resident",
    label: copy.value.resident,
    hint: copy.value.residentHint,
    checked: state.value.resident,
    disabled: loading.value || saving.value,
    toggle: (next: boolean) => apply(next, state.value.login),
  },
  {
    id: "login",
    label: copy.value.login,
    hint: state.value.loginSupported || loading.value ? copy.value.loginHint : copy.value.loginUnsupported,
    checked: state.value.login,
    disabled: loading.value || saving.value || !state.value.loginSupported,
    toggle: (next: boolean) => apply(state.value.resident, next),
  },
]);

onMounted(() => void run(getTaskDesktop, loading));
</script>

<template>
  <section class="space-y-3 rounded-xl border border-border bg-secondary/40 p-4">
    <div>
      <h3 class="text-xs font-semibold text-foreground">{{ copy.title }}</h3>
      <p class="mt-0.5 text-[11px] text-muted-foreground">{{ copy.subtitle }}</p>
    </div>
    <div class="divide-y divide-sidebar-border border-t border-sidebar-border pt-2">
      <div v-for="row in rows" :key="row.id" class="flex items-start justify-between gap-4 py-2 first:pt-0 last:pb-0">
        <div class="min-w-0">
          <p class="text-xs font-medium text-foreground">{{ row.label }}</p>
          <p class="mt-0.5 text-[11px] text-muted-foreground">{{ row.hint }}</p>
        </div>
        <SettingsSwitch class="mt-0.5" :label="row.label" :checked="row.checked" :disabled="row.disabled" @update:checked="row.toggle" />
      </div>
    </div>
    <Alert v-if="error" variant="destructive"><AlertDescription>{{ error }}</AlertDescription></Alert>
  </section>
</template>
