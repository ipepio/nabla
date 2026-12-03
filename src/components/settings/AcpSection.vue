<script setup lang="ts">
import { onBeforeUnmount, onMounted, reactive, ref } from "vue";
import {
  CheckCircle2Icon,
  LogInIcon,
  PlusIcon,
  RefreshCwIcon,
  SlidersHorizontalIcon,
  TerminalIcon,
  Trash2Icon,
  XCircleIcon,
} from "@lucide/vue";
import { Button } from "@/components/ui/button";
import {
  acpDeleteCustomAgent,
  acpListAgents,
  acpSaveCustomAgent,
  acpSetAgentEnabled,
  acpSetAgentExtraArgs,
  acpStartLogin,
  closeShell,
  commandErrorMessage,
  subscribeShellOutput,
  writeShell,
} from "@/contracts/commands";
import type { AcpAgentStatus, ShellOutputEvent } from "@/contracts/types";
import { useI18n } from "@/lib/i18n";
import { acpPreferences, setAcpPreferences } from "@/lib/preferences";

const emit = defineEmits<{
  (e: "signed-in"): void;
}>();

const { t } = useI18n();

const agents = ref<AcpAgentStatus[]>([]);
const loading = ref(false);
const error = ref<string | null>(null);
const loginSessionId = ref<string | null>(null);
const loginAgentName = ref<string>("");
const loginLog = ref<string>("");
const loginInput = ref<string>("");
let unlistenShell: (() => void) | null = null;

// Per-agent extra launch flags editor state
const editingFlagsId = ref<string | null>(null);
const flagDrafts = reactive<Record<string, string>>({});
const savingFlagsId = ref<string | null>(null);

// Custom ACP CLI form state
const showAddForm = ref(false);
const savingCustom = ref(false);
const customName = ref("");
const customCommand = ref("");
const customArgs = ref("acp");
const customLoginCommand = ref("");

async function load(): Promise<void> {
  loading.value = true;
  error.value = null;
  try {
    agents.value = await acpListAgents();
  } catch (err) {
    error.value = commandErrorMessage(err);
  } finally {
    loading.value = false;
  }
}

function splitArgs(raw: string): string[] {
  return raw
    .trim()
    .split(/\s+/)
    .filter((s) => s.length > 0);
}

function fullCommandPreview(agent: AcpAgentStatus): string {
  const parts = [agent.command, ...agent.args, ...(agent.extraArgs ?? [])];
  return parts.join(" ");
}

function toggleFlagsEditor(agent: AcpAgentStatus): void {
  if (editingFlagsId.value === agent.id) {
    editingFlagsId.value = null;
    return;
  }
  editingFlagsId.value = agent.id;
  flagDrafts[agent.id] = (agent.extraArgs ?? []).join(" ");
}

async function saveExtraFlags(agent: AcpAgentStatus): Promise<void> {
  savingFlagsId.value = agent.id;
  error.value = null;
  try {
    const parsed = splitArgs(flagDrafts[agent.id] ?? "");
    agents.value = await acpSetAgentExtraArgs(agent.id, parsed);
    editingFlagsId.value = null;
  } catch (err) {
    error.value = commandErrorMessage(err);
  } finally {
    savingFlagsId.value = null;
  }
}

function toggleOrchestrateViaNabla(): void {
  void setAcpPreferences({
    orchestrateViaNabla: !acpPreferences.value.orchestrateViaNabla,
  });
}

function toggleInjectMcpTools(): void {
  void setAcpPreferences({
    injectMcpTools: !acpPreferences.value.injectMcpTools,
  });
}

async function addCustomAgent(): Promise<void> {
  if (!customName.value.trim() || !customCommand.value.trim()) return;
  savingCustom.value = true;
  error.value = null;
  try {
    agents.value = await acpSaveCustomAgent({
      name: customName.value.trim(),
      command: customCommand.value.trim(),
      args: splitArgs(customArgs.value),
      loginCommand: customLoginCommand.value.trim() || null,
      loginArgs: [],
    });
    customName.value = "";
    customCommand.value = "";
    customArgs.value = "acp";
    customLoginCommand.value = "";
    showAddForm.value = false;
    emit("signed-in");
  } catch (err) {
    error.value = commandErrorMessage(err);
  } finally {
    savingCustom.value = false;
  }
}

async function toggleEnabled(agent: AcpAgentStatus): Promise<void> {
  error.value = null;
  try {
    agents.value = await acpSetAgentEnabled(agent.id, !agent.enabled);
    emit("signed-in");
  } catch (err) {
    error.value = commandErrorMessage(err);
  }
}

async function removeCustomAgent(agentId: string): Promise<void> {
  error.value = null;
  try {
    agents.value = await acpDeleteCustomAgent(agentId);
    emit("signed-in");
  } catch (err) {
    error.value = commandErrorMessage(err);
  }
}

function stripAnsi(raw: string): string {
  // eslint-disable-next-line no-control-regex
  return raw
    .replace(/\x1b\[[0-9;?]*[ -/]*[@-~]/g, "")
    .replace(/\x1b\][^\x07]*\x07/g, "");
}

async function startLogin(agent: AcpAgentStatus): Promise<void> {
  error.value = null;
  await closeLoginSession();
  try {
    if (!unlistenShell) {
      unlistenShell = await subscribeShellOutput((ev: ShellOutputEvent) => {
        if (!loginSessionId.value || ev.sessionId !== loginSessionId.value) return;
        if (ev.data) {
          loginLog.value = (loginLog.value + stripAnsi(ev.data)).slice(-8000);
        }
        if (ev.stream === "exit") {
          loginSessionId.value = null;
          void load();
          emit("signed-in");
        }
      });
    }
    loginAgentName.value = agent.name;
    loginLog.value = "";
    const opened = await acpStartLogin(agent.id);
    loginSessionId.value = opened.sessionId;
  } catch (err) {
    error.value = commandErrorMessage(err);
  }
}

async function sendLoginInput(): Promise<void> {
  if (!loginSessionId.value) return;
  const text = loginInput.value;
  loginInput.value = "";
  try {
    await writeShell(loginSessionId.value, `${text}\r`);
  } catch (err) {
    error.value = commandErrorMessage(err);
  }
}

async function closeLoginSession(): Promise<void> {
  if (!loginSessionId.value) return;
  const sid = loginSessionId.value;
  loginSessionId.value = null;
  try {
    await closeShell(sid);
  } catch {
    // ignore
  }
  await load();
  emit("signed-in");
}

onMounted(() => {
  void load();
});

onBeforeUnmount(() => {
  if (unlistenShell) {
    unlistenShell();
    unlistenShell = null;
  }
  if (loginSessionId.value) {
    void closeShell(loginSessionId.value).catch(() => {});
  }
});
</script>

<template>
  <div class="space-y-5">
    <!-- ACP Behavior controls -->
    <section class="space-y-3 rounded-xl border border-border bg-secondary/40 p-4">
      <div class="min-w-0">
        <h3 class="text-xs font-semibold text-foreground">
          {{ t("settings.acp.behavior.title") }}
        </h3>
        <p class="mt-0.5 text-[11px] text-muted-foreground">
          {{ t("settings.acp.behavior.description") }}
        </p>
      </div>

      <div class="divide-y divide-sidebar-border">
        <div class="flex items-start justify-between gap-4 py-2.5 first:pt-0 last:pb-0">
          <div class="min-w-0">
            <p class="text-xs font-medium text-foreground">
              {{ t("settings.acp.orchestrateViaNabla") }}
            </p>
            <p class="mt-0.5 text-[11px] text-muted-foreground">
              {{ t("settings.acp.orchestrateViaNabla.description") }}
            </p>
          </div>
          <button
            type="button"
            role="switch"
            :aria-checked="acpPreferences.orchestrateViaNabla"
            :aria-label="t('settings.acp.orchestrateViaNabla')"
            :class="[
              'relative mt-0.5 inline-flex h-5 w-9 shrink-0 items-center rounded-full border outline-hidden transition-colors focus-visible:ring-2 focus-visible:ring-ring',
              acpPreferences.orchestrateViaNabla
                ? 'border-primary/40 bg-primary/15'
                : 'border-border bg-accent',
            ]"
            @click="toggleOrchestrateViaNabla"
          >
            <span
              :class="[
                'size-3.5 rounded-full transition-transform',
                acpPreferences.orchestrateViaNabla
                  ? 'translate-x-4.5 bg-primary'
                  : 'translate-x-0.5 bg-muted-foreground',
              ]"
              aria-hidden="true"
            />
          </button>
        </div>

        <div class="flex items-start justify-between gap-4 py-2.5 first:pt-0 last:pb-0">
          <div class="min-w-0">
            <p class="text-xs font-medium text-foreground">
              {{ t("settings.acp.injectMcpTools") }}
            </p>
            <p class="mt-0.5 text-[11px] text-muted-foreground">
              {{ t("settings.acp.injectMcpTools.description") }}
            </p>
          </div>
          <button
            type="button"
            role="switch"
            :aria-checked="acpPreferences.injectMcpTools"
            :aria-label="t('settings.acp.injectMcpTools')"
            :class="[
              'relative mt-0.5 inline-flex h-5 w-9 shrink-0 items-center rounded-full border outline-hidden transition-colors focus-visible:ring-2 focus-visible:ring-ring',
              acpPreferences.injectMcpTools
                ? 'border-primary/40 bg-primary/15'
                : 'border-border bg-accent',
            ]"
            @click="toggleInjectMcpTools"
          >
            <span
              :class="[
                'size-3.5 rounded-full transition-transform',
                acpPreferences.injectMcpTools
                  ? 'translate-x-4.5 bg-primary'
                  : 'translate-x-0.5 bg-muted-foreground',
              ]"
              aria-hidden="true"
            />
          </button>
        </div>
      </div>
    </section>

    <!-- Detected & custom ACP CLIs -->
    <section class="space-y-3">
      <div class="flex flex-wrap items-center justify-between gap-3">
        <div class="min-w-0">
          <h3 class="text-xs font-semibold text-foreground">
            {{ t("settings.acp.clis.title") }}
          </h3>
          <p class="mt-0.5 text-[11px] text-muted-foreground">
            {{ t("settings.acp.clis.description") }}
          </p>
        </div>
        <div class="flex items-center gap-1.5">
          <Button
            variant="outline"
            size="sm"
            class="h-7 gap-1 text-xs"
            @click="showAddForm = !showAddForm"
          >
            <PlusIcon class="size-3.5" />
            {{ t("settings.acp.addCli") }}
          </Button>
          <Button
            variant="outline"
            size="sm"
            class="h-7 gap-1.5 text-xs"
            :disabled="loading"
            @click="load"
          >
            <RefreshCwIcon class="size-3.5" :class="loading ? 'animate-spin' : ''" />
            {{ t("settings.acp.refresh") }}
          </Button>
        </div>
      </div>

      <form
        v-if="showAddForm"
        class="space-y-2.5 rounded-xl border border-border bg-card p-3"
        @submit.prevent="addCustomAgent"
      >
        <div class="grid grid-cols-1 gap-2 sm:grid-cols-2">
          <label class="space-y-1 text-[11px] text-muted-foreground">
            <span>{{ t("settings.acp.custom.name") }}</span>
            <input
              v-model="customName"
              type="text"
              required
              placeholder="e.g. Z.ai Code"
              class="h-7 w-full rounded-md border border-border bg-background px-2 text-xs text-foreground outline-hidden focus-visible:ring-1 focus-visible:ring-ring"
            />
          </label>
          <label class="space-y-1 text-[11px] text-muted-foreground">
            <span>{{ t("settings.acp.custom.command") }}</span>
            <input
              v-model="customCommand"
              type="text"
              required
              placeholder="e.g. zai or /usr/local/bin/my-agent"
              class="h-7 w-full rounded-md border border-border bg-background px-2 font-mono text-xs text-foreground outline-hidden focus-visible:ring-1 focus-visible:ring-ring"
            />
          </label>
          <label class="space-y-1 text-[11px] text-muted-foreground">
            <span>{{ t("settings.acp.custom.args") }}</span>
            <input
              v-model="customArgs"
              type="text"
              placeholder="e.g. acp or --acp"
              class="h-7 w-full rounded-md border border-border bg-background px-2 font-mono text-xs text-foreground outline-hidden focus-visible:ring-1 focus-visible:ring-ring"
            />
          </label>
          <label class="space-y-1 text-[11px] text-muted-foreground">
            <span>{{ t("settings.acp.custom.loginCommand") }}</span>
            <input
              v-model="customLoginCommand"
              type="text"
              :placeholder="t('settings.acp.custom.loginPlaceholder')"
              class="h-7 w-full rounded-md border border-border bg-background px-2 font-mono text-xs text-foreground outline-hidden focus-visible:ring-1 focus-visible:ring-ring"
            />
          </label>
        </div>
        <div class="flex justify-end gap-1.5">
          <Button
            type="button"
            variant="ghost"
            size="sm"
            class="h-7 text-xs"
            @click="showAddForm = false"
          >
            {{ t("common.cancel") }}
          </Button>
          <Button type="submit" size="sm" class="h-7 text-xs" :disabled="savingCustom">
            {{ t("settings.acp.custom.save") }}
          </Button>
        </div>
      </form>

      <div
        v-if="error"
        class="rounded-lg border border-destructive/40 bg-destructive/10 px-3 py-2 text-xs text-destructive"
      >
        {{ error }}
      </div>

      <div
        v-if="!loading && agents.length === 0"
        class="rounded-xl border border-dashed border-border bg-secondary/20 px-4 py-6 text-center"
      >
        <p class="text-xs font-medium text-foreground">
          {{ t("settings.acp.empty.title") }}
        </p>
        <p class="mt-1 text-[11px] text-muted-foreground">
          {{ t("settings.acp.empty.description") }}
        </p>
      </div>

      <div v-else class="space-y-2">
        <div
          v-for="agent in agents"
          :key="agent.id"
          class="space-y-2 rounded-lg border border-border bg-secondary/40 px-3 py-2.5"
        >
          <div class="flex flex-wrap items-center justify-between gap-3">
            <div class="min-w-0 flex-1 space-y-1">
              <div class="flex flex-wrap items-center gap-2">
                <span class="text-xs font-medium text-foreground">
                  {{ agent.name }}
                </span>
                <span
                  v-if="agent.installed && agent.authenticated"
                  class="inline-flex items-center gap-1 rounded-full bg-primary/15 px-2 py-0.5 text-[10px] font-medium text-primary"
                >
                  <CheckCircle2Icon class="size-3" />
                  {{ t("settings.acp.status.ready") }}
                </span>
                <span
                  v-else-if="agent.installed"
                  class="inline-flex items-center gap-1 rounded-full border border-border bg-secondary px-2 py-0.5 text-[10px] font-medium text-foreground"
                >
                  {{ t("settings.acp.status.signInNeeded") }}
                </span>
                <span
                  v-else
                  class="inline-flex items-center gap-1 rounded-full bg-muted px-2 py-0.5 text-[10px] font-medium text-muted-foreground"
                >
                  <XCircleIcon class="size-3" />
                  {{ t("settings.acp.status.notInstalled") }}
                </span>
              </div>
              <p class="text-[11px] text-muted-foreground">
                {{ agent.installed ? agent.description : agent.hint }}
              </p>
              <p
                v-if="agent.installed"
                class="truncate font-mono text-[10px] text-muted-foreground/80"
                :title="fullCommandPreview(agent)"
              >
                $ {{ fullCommandPreview(agent) }}
              </p>
            </div>

            <div class="flex shrink-0 items-center gap-1.5">
              <Button
                v-if="agent.installed"
                :variant="agent.enabled ? 'default' : 'secondary'"
                size="sm"
                class="h-7 text-xs"
                @click="toggleEnabled(agent)"
              >
                {{ agent.enabled ? t("settings.acp.enabled") : t("settings.acp.enable") }}
              </Button>
              <Button
                v-if="agent.installed"
                variant="outline"
                size="sm"
                class="h-7 gap-1 text-xs"
                :title="t('settings.acp.extraFlags.button')"
                @click="toggleFlagsEditor(agent)"
              >
                <SlidersHorizontalIcon class="size-3.5" />
                {{ t("settings.acp.extraFlags.short") }}
              </Button>
              <Button
                v-if="agent.installed"
                variant="outline"
                size="sm"
                class="h-7 gap-1.5 text-xs"
                @click="startLogin(agent)"
              >
                <LogInIcon class="size-3.5" />
                {{
                  agent.authenticated
                    ? t("settings.acp.reauth")
                    : t("settings.acp.signIn")
                }}
              </Button>
              <Button
                v-if="agent.custom"
                variant="ghost"
                size="icon-xs"
                class="text-muted-foreground hover:text-destructive"
                :title="t('settings.acp.removeCustom')"
                @click="removeCustomAgent(agent.id)"
              >
                <Trash2Icon class="size-3.5" />
              </Button>
            </div>
          </div>

          <form
            v-if="editingFlagsId === agent.id"
            class="flex flex-wrap items-center gap-2 border-t border-border/60 pt-2"
            @submit.prevent="saveExtraFlags(agent)"
          >
            <label class="flex-1 min-w-48 space-y-1 text-[11px] text-muted-foreground">
              <span>{{ t("settings.acp.extraFlags.label") }}</span>
              <input
                v-model="flagDrafts[agent.id]"
                type="text"
                :placeholder="t('settings.acp.extraFlags.placeholder')"
                class="h-7 w-full rounded-md border border-border bg-background px-2 font-mono text-xs text-foreground outline-hidden focus-visible:ring-1 focus-visible:ring-ring"
              />
            </label>
            <div class="flex items-end gap-1.5 self-end">
              <Button
                type="button"
                variant="ghost"
                size="sm"
                class="h-7 text-xs"
                @click="editingFlagsId = null"
              >
                {{ t("common.cancel") }}
              </Button>
              <Button
                type="submit"
                size="sm"
                class="h-7 text-xs"
                :disabled="savingFlagsId === agent.id"
              >
                {{ t("settings.acp.extraFlags.save") }}
              </Button>
            </div>
          </form>
        </div>
      </div>

      <div
        v-if="loginSessionId"
        class="space-y-2 rounded-xl border border-border bg-card p-3"
      >
        <div class="flex items-center justify-between gap-2">
          <div class="flex items-center gap-1.5 text-xs font-medium text-foreground">
            <TerminalIcon class="size-3.5 text-primary" />
            {{ t("settings.acp.login.title", { name: loginAgentName }) }}
          </div>
          <Button variant="ghost" size="sm" class="h-6 text-xs" @click="closeLoginSession">
            {{ t("common.close") }}
          </Button>
        </div>
        <pre
          class="max-h-52 overflow-y-auto whitespace-pre-wrap rounded-md bg-secondary/60 p-2.5 font-mono text-[11px] leading-relaxed text-foreground"
        >{{ loginLog || t("settings.acp.login.starting") }}</pre>
        <form class="flex items-center gap-2" @submit.prevent="sendLoginInput">
          <input
            v-model="loginInput"
            type="text"
            :placeholder="t('settings.acp.login.inputPlaceholder')"
            class="h-7 flex-1 rounded-md border border-border bg-background px-2 text-xs text-foreground outline-hidden focus-visible:ring-1 focus-visible:ring-ring"
          />
          <Button type="submit" size="sm" class="h-7 text-xs">
            {{ t("settings.acp.login.send") }}
          </Button>
        </form>
      </div>
    </section>
  </div>
</template>
