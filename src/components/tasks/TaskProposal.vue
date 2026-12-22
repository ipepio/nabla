<script setup lang="ts">
// Conversational Task proposal card (phase 5). Never creates or runs tasks:
// emits one editable draft with `automatic: false` for TaskEditor.
import { computed, onBeforeUnmount, onMounted, ref, watch } from "vue";
import { CircleAlertIcon, ClockIcon, MessageSquareIcon, XIcon } from "@lucide/vue";
import { Alert, AlertDescription } from "@/components/ui/alert";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Textarea } from "@/components/ui/textarea";
import { commandErrorMessage, getSettings, sessionHistoryPage } from "@/contracts/commands";
import type { TaskDraft, WorkspaceInfo } from "@/contracts/types";
import { PROPOSAL_COPY, buildTaskProposal, extractSelectableMessages, type ProposalWarning, type SelectableMessage } from "./proposal";
import { useTaskI18n } from "./task-copy";
import { cloneTaskDraft, type TaskDefaultsInput } from "./task-form";

const props = defineProps<{ workspace: WorkspaceInfo; sessionId: string | null }>();
const emit = defineEmits<{ draft: [draft: TaskDraft]; close: []; manage: [] }>();

const { locale, t } = useTaskI18n();
const copy = computed(() => PROPOSAL_COPY[locale.value] ?? PROPOSAL_COPY.en);

const requestText = ref("");
const defaults = ref<TaskDefaultsInput>({});
const pickerOpen = ref(false);
const historyLoading = ref(false);
const historyError = ref<string | null>(null);
const messages = ref<SelectableMessage[]>([]);
const selectedId = ref<string | null>(null);
let fetchSeq = 0;
let disposed = false;

const selectedMessage = computed(() => messages.value.find((m) => m.id === selectedId.value) ?? null);
const proposal = computed(() =>
  buildTaskProposal({ request: requestText.value, selectedMessage: selectedMessage.value, defaults: defaults.value }),
);
const warningText = (code: ProposalWarning) => copy.value[`warn_${code}`];

async function loadDefaults(): Promise<void> {
  try {
    const s = await getSettings();
    if (!disposed) defaults.value = { provider: s.provider, model: s.model, effort: s.thinkingLevel };
  } catch {
    // Keep empty defaults; TaskEditor lets the user pick a model explicitly.
  }
}

async function toggleMessagePicker(): Promise<void> {
  if (pickerOpen.value) { pickerOpen.value = false; return; }
  const sid = props.sessionId;
  if (!sid) return;
  pickerOpen.value = true;
  const seq = ++fetchSeq;
  historyLoading.value = true;
  historyError.value = null;
  try {
    const page = await sessionHistoryPage(sid, null);
    if (disposed || seq !== fetchSeq || props.sessionId !== sid) return;
    messages.value = extractSelectableMessages(page.messages);
  } catch (cause) {
    if (!disposed && seq === fetchSeq) historyError.value = commandErrorMessage(cause);
  } finally {
    if (!disposed && seq === fetchSeq) historyLoading.value = false;
  }
}

function submitDraft(): void {
  if (proposal.value.canReview) emit("draft", cloneTaskDraft(proposal.value.draft));
}

watch(() => [props.workspace.id, props.sessionId] as const, () => {
  fetchSeq += 1;
  pickerOpen.value = false;
  historyLoading.value = false;
  historyError.value = null;
  messages.value = [];
  selectedId.value = null;
});

onMounted(() => void loadDefaults());
onBeforeUnmount(() => { disposed = true; fetchSeq += 1; });
</script>

<template>
  <section class="space-y-2.5 rounded-lg border border-border bg-card p-3 text-foreground">
    <header class="flex items-center justify-between gap-2">
      <div class="min-w-0">
        <h2 class="truncate text-xs font-semibold">{{ copy.title }}</h2>
        <p class="truncate text-[11px] text-muted-foreground">{{ workspace.name }}</p>
      </div>
      <div class="flex shrink-0 items-center gap-1">
        <Button type="button" variant="outline" size="xs" @click="emit('manage')">{{ copy.manage }}</Button>
        <Button type="button" variant="ghost" size="icon-xs" :aria-label="copy.close" @click="emit('close')"><XIcon /></Button>
      </div>
    </header>

    <Textarea :model-value="requestText" rows="2" class="text-xs" :placeholder="copy.placeholder" @update:model-value="requestText = String($event)" />

    <div class="flex flex-wrap items-center justify-between gap-2">
      <Badge v-if="proposal.draft.schedule" variant="outline" class="gap-1 text-[11px] tabular-nums">
        <ClockIcon class="size-3" aria-hidden="true" />
        {{ t(`schedule.kind.${proposal.draft.schedule.kind}`) }} · {{ proposal.draft.schedule.start }} ({{ proposal.draft.schedule.zone }})
      </Badge>
      <Badge v-else variant="secondary" class="text-[11px]">{{ t("board.manualOnly") }}</Badge>
      <Button v-if="sessionId" type="button" variant="ghost" size="xs" @click="void toggleMessagePicker()">
        <MessageSquareIcon data-icon="inline-start" />
        {{ pickerOpen ? copy.hidePicker : copy.pickBtn }}
      </Button>
    </div>

    <div v-if="selectedMessage" class="flex items-center justify-between gap-2 rounded-md border border-primary/30 bg-primary/10 px-2.5 py-1 text-[11px]">
      <span class="truncate">{{ copy.selectedNote }} {{ selectedMessage.preview }}</span>
      <Button type="button" variant="ghost" size="xs" @click="selectedId = null">{{ copy.clearPick }}</Button>
    </div>

    <div v-if="pickerOpen" class="max-h-36 space-y-1 overflow-y-auto rounded-md border border-border bg-secondary/20 p-1.5">
      <p v-if="historyLoading" class="px-1.5 py-1 text-[11px] text-muted-foreground">{{ copy.loadingChat }}</p>
      <p v-else-if="historyError" class="px-1.5 py-1 text-[11px] text-destructive">{{ historyError }}</p>
      <p v-else-if="messages.length === 0" class="px-1.5 py-1 text-[11px] text-muted-foreground">{{ copy.noMessages }}</p>
      <button
        v-for="msg in messages"
        :key="msg.id"
        type="button"
        class="block w-full truncate rounded px-2 py-1 text-left text-[11px] hover:bg-accent"
        :class="selectedId === msg.id ? 'bg-primary/15 font-medium' : ''"
        @click="selectedId = selectedId === msg.id ? null : msg.id"
      >
        <span class="uppercase text-muted-foreground">{{ msg.role }}:</span> {{ msg.preview }}
      </button>
    </div>

    <Alert v-if="proposal.warnings.length > 0" class="border-warning/40 bg-warning/10 py-2">
      <CircleAlertIcon class="size-3.5 text-warning" aria-hidden="true" />
      <AlertDescription class="space-y-0.5 text-[11px]">
        <p v-for="code in proposal.warnings" :key="code">{{ warningText(code) }}</p>
      </AlertDescription>
    </Alert>

    <footer class="flex items-center justify-between gap-2 border-t border-border pt-2">
      <span class="text-[11px] text-muted-foreground">{{ copy.autoOff }}</span>
      <Button type="button" size="xs" :disabled="!proposal.canReview" @click="submitDraft">{{ copy.reviewBtn }}</Button>
    </footer>
  </section>
</template>
