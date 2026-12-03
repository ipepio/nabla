<script setup lang="ts">
import { computed, ref, watch } from "vue";
import {
  ContainerIcon,
  FolderOpenIcon,
  GitBranchIcon,
  PlusIcon,
  RefreshCwIcon,
  Trash2Icon,
} from "@lucide/vue";
import { Alert, AlertDescription } from "@/components/ui/alert";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import {
  addWorkspace,
  commandErrorMessage,
  worktreeCreate,
  worktreeList,
  worktreeRemove,
} from "@/contracts/commands";
import type {
  GitWorktreeInfo,
  WorkspaceInfo,
  WorktreeListResult,
} from "@/contracts/types";
import { useI18n } from "@/lib/i18n";

const open = defineModel<boolean>("open", { default: false });

const props = defineProps<{
  workspace: WorkspaceInfo | null;
  registeredWorkspaces: WorkspaceInfo[];
}>();

const emit = defineEmits<{
  (
    e: "open-workspace",
    payload: { workspace: WorkspaceInfo; startDockerSkill?: boolean },
  ): void;
  (e: "worktree-removed", payload: { path: string; workspaceId: number | null }): void;
  (e: "refresh"): void;
}>();

const { t } = useI18n();

const listing = ref<WorktreeListResult | null>(null);
const loading = ref(false);
const error = ref<string | null>(null);
const notice = ref<string | null>(null);

// Create form
const branchDraft = ref("");
const baseRefDraft = ref("");
const autoStartDocker = ref(false);
const creating = ref(false);

// Inline removal confirmation
const confirmingPath = ref<string | null>(null);
const stopDockerOnRemove = ref(true);
const forceRemove = ref(false);
const removingPath = ref<string | null>(null);

function branchToSlug(raw: string): string {
  return raw
    .trim()
    .toLowerCase()
    .replace(/[^a-z0-9_.]+/g, "-")
    .replace(/^[-.]+|[-.]+$/g, "") || "worktree";
}

const targetPathPreview = computed<string | null>(() => {
  const root = listing.value?.worktreesDir;
  const branch = branchDraft.value.trim();
  if (!root || !branch) return null;
  const sep = root.includes("\\") ? "\\" : "/";
  return `${root}${sep}${branchToSlug(branch)}`;
});

function registeredFor(path: string): WorkspaceInfo | undefined {
  return props.registeredWorkspaces.find((w) => w.path === path);
}

async function load(): Promise<void> {
  const ws = props.workspace;
  if (!ws) return;
  loading.value = true;
  error.value = null;
  try {
    listing.value = await worktreeList(ws.id);
    autoStartDocker.value = listing.value.hasDockerCompose;
  } catch (cause) {
    error.value = commandErrorMessage(cause);
    listing.value = null;
  } finally {
    loading.value = false;
  }
}

async function handleCreate(): Promise<void> {
  const ws = props.workspace;
  const branch = branchDraft.value.trim();
  if (!ws || !branch || creating.value) return;
  creating.value = true;
  error.value = null;
  notice.value = null;
  try {
    const base = baseRefDraft.value.trim() || null;
    const created = await worktreeCreate(ws.id, branch, base);
    const shouldStartDocker = autoStartDocker.value;
    branchDraft.value = "";
    baseRefDraft.value = "";
    emit("refresh");
    emit("open-workspace", {
      workspace: created.workspace,
      startDockerSkill: shouldStartDocker,
    });
    open.value = false;
  } catch (cause) {
    error.value = commandErrorMessage(cause);
  } finally {
    creating.value = false;
  }
}

async function handleOpenWorktree(wt: GitWorktreeInfo): Promise<void> {
  error.value = null;
  const existing = registeredFor(wt.path);
  if (existing) {
    emit("open-workspace", { workspace: existing });
    open.value = false;
    return;
  }
  try {
    const repoName = listing.value?.repoName ?? props.workspace?.name ?? "repo";
    const label = wt.branch ? `${repoName} · ${wt.branch}` : repoName;
    const added = await addWorkspace(wt.path, label);
    emit("refresh");
    emit("open-workspace", { workspace: added });
    open.value = false;
  } catch (cause) {
    error.value = commandErrorMessage(cause);
  }
}

function beginRemove(wt: GitWorktreeInfo): void {
  confirmingPath.value = wt.path;
  stopDockerOnRemove.value = Boolean(wt.composeProject || wt.hasNablaDockerOverride);
  forceRemove.value = false;
  error.value = null;
  notice.value = null;
}

async function confirmRemove(wt: GitWorktreeInfo): Promise<void> {
  const ws = props.workspace;
  if (!ws || removingPath.value !== null) return;
  removingPath.value = wt.path;
  error.value = null;
  notice.value = null;
  try {
    const result = await worktreeRemove(
      ws.id,
      wt.path,
      stopDockerOnRemove.value,
      forceRemove.value,
    );
    confirmingPath.value = null;
    if (result.dockerNote) {
      notice.value = result.dockerNote;
    }
    emit("worktree-removed", {
      path: result.removedPath,
      workspaceId: result.removedWorkspaceId,
    });
    emit("refresh");
    await load();
  } catch (cause) {
    error.value = commandErrorMessage(cause);
  } finally {
    removingPath.value = null;
  }
}

watch(
  [open, () => props.workspace?.id ?? null],
  ([isOpen]) => {
    if (isOpen) {
      confirmingPath.value = null;
      notice.value = null;
      void load();
    }
  },
);
</script>

<template>
  <Dialog v-model:open="open">
    <DialogContent
      class="flex max-h-[85vh] flex-col gap-4 overflow-hidden sm:max-w-xl"
    >
      <DialogHeader class="min-w-0 pr-8">
        <div class="flex min-w-0 items-center justify-between gap-2">
          <DialogTitle class="flex min-w-0 items-center gap-2 text-sm">
            <GitBranchIcon class="size-4 shrink-0 text-primary" aria-hidden="true" />
            <span class="truncate">{{ t("worktrees.title") }}</span>
          </DialogTitle>
          <Button
            variant="ghost"
            size="icon-xs"
            class="shrink-0"
            :disabled="loading"
            :aria-label="t('settings.acp.refresh')"
            @click="load"
          >
            <RefreshCwIcon class="size-3.5" :class="loading ? 'animate-spin' : ''" />
          </Button>
        </div>
        <DialogDescription class="text-xs text-muted-foreground">
          {{ t("worktrees.description") }}
        </DialogDescription>
      </DialogHeader>

      <Alert v-if="error" variant="destructive" class="min-w-0">
        <AlertDescription class="text-xs break-words">{{ error }}</AlertDescription>
      </Alert>

      <div
        v-if="notice"
        class="min-w-0 rounded-lg border border-border bg-secondary/40 px-3 py-2 text-xs text-foreground"
      >
        {{ notice }}
      </div>

      <div v-if="loading && !listing" class="py-6 text-center text-xs text-muted-foreground">
        {{ t("common.loading") }}
      </div>

      <div
        v-else-if="listing && !listing.isGitRepo"
        class="rounded-xl border border-dashed border-border px-4 py-6 text-center text-xs text-muted-foreground"
      >
        {{ t("worktrees.notGitRepo") }}
      </div>

      <div v-else-if="listing" class="flex min-h-0 min-w-0 flex-1 flex-col gap-4">
        <!-- Existing worktrees list -->
        <div class="min-h-0 min-w-0 flex-1 space-y-2 overflow-y-auto pr-0.5">
          <div
            v-for="wt in listing.worktrees"
            :key="wt.path"
            class="min-w-0 space-y-2 rounded-lg border border-border bg-secondary/35 px-3 py-2.5"
          >
            <div class="flex min-w-0 items-center justify-between gap-2">
              <div class="min-w-0 flex-1 space-y-0.5">
                <div class="flex min-w-0 flex-wrap items-center gap-1.5">
                  <span class="truncate font-mono text-xs font-semibold text-foreground">
                    {{ wt.branch ?? (wt.isDetached ? wt.head : t("worktrees.bare")) }}
                  </span>
                  <span
                    v-if="wt.isMain"
                    class="shrink-0 rounded-full bg-primary/15 px-2 py-0.5 text-[10px] font-medium text-primary"
                  >
                    {{ t("worktrees.mainBadge") }}
                  </span>
                  <span
                    v-if="wt.composeProject || wt.hasNablaDockerOverride"
                    class="inline-flex max-w-full shrink-0 items-center gap-1 rounded-full border border-border bg-background/80 px-2 py-0.5 font-mono text-[10px] text-muted-foreground"
                  >
                    <ContainerIcon class="size-3 shrink-0 text-primary" aria-hidden="true" />
                    <span class="truncate">{{ wt.composeProject ?? "docker-compose" }}</span>
                  </span>
                </div>
                <p class="truncate font-mono text-[10.5px] text-muted-foreground" :title="wt.path">
                  {{ wt.path }}
                </p>
              </div>

              <div class="flex shrink-0 items-center gap-1.5">
                <Button
                  variant="outline"
                  size="sm"
                  class="h-7 gap-1 text-xs"
                  @click="handleOpenWorktree(wt)"
                >
                  <FolderOpenIcon class="size-3.5" />
                  {{ t("worktrees.open") }}
                </Button>
                <Button
                  v-if="!wt.isMain"
                  variant="ghost"
                  size="icon-xs"
                  class="text-muted-foreground hover:text-destructive"
                  :aria-label="t('worktrees.remove')"
                  :title="t('worktrees.remove')"
                  @click="beginRemove(wt)"
                >
                  <Trash2Icon class="size-3.5" />
                </Button>
              </div>
            </div>

            <!-- Inline remove confirmation -->
            <div
              v-if="confirmingPath === wt.path"
              class="space-y-2 border-t border-border/60 pt-2 text-xs"
            >
              <label
                v-if="wt.composeProject || wt.hasNablaDockerOverride"
                class="flex items-center gap-2 text-[11px] text-foreground"
              >
                <input
                  v-model="stopDockerOnRemove"
                  type="checkbox"
                  class="accent-primary"
                />
                <span>{{
                  t("worktrees.stopDocker", {
                    project: wt.composeProject ?? "docker-compose",
                  })
                }}</span>
              </label>
              <label class="flex items-center gap-2 text-[11px] text-muted-foreground">
                <input v-model="forceRemove" type="checkbox" class="accent-primary" />
                <span>{{ t("worktrees.forceRemove") }}</span>
              </label>
              <div class="flex justify-end gap-1.5">
                <Button
                  type="button"
                  variant="ghost"
                  size="sm"
                  class="h-7 text-xs"
                  @click="confirmingPath = null"
                >
                  {{ t("common.cancel") }}
                </Button>
                <Button
                  type="button"
                  variant="destructive"
                  size="sm"
                  class="h-7 text-xs"
                  :disabled="removingPath === wt.path"
                  @click="confirmRemove(wt)"
                >
                  {{ t("worktrees.confirmRemove") }}
                </Button>
              </div>
            </div>
          </div>
        </div>

        <!-- Create new worktree form -->
        <form
          class="min-w-0 shrink-0 space-y-3 rounded-xl border border-border bg-card p-3.5"
          @submit.prevent="handleCreate"
        >
          <div class="flex items-center gap-1.5 text-xs font-semibold text-foreground">
            <PlusIcon class="size-3.5 text-primary" aria-hidden="true" />
            {{ t("worktrees.create.title") }}
          </div>

          <div class="grid min-w-0 grid-cols-1 gap-2.5 sm:grid-cols-2">
            <label class="min-w-0 space-y-1 text-[11px] text-muted-foreground">
              <span>{{ t("worktrees.create.branch") }}</span>
              <Input
                v-model="branchDraft"
                type="text"
                required
                class="h-8 w-full font-mono text-xs"
                :placeholder="t('worktrees.create.branchPlaceholder')"
              />
            </label>
            <label class="min-w-0 space-y-1 text-[11px] text-muted-foreground">
              <span>{{ t("worktrees.create.baseRef") }}</span>
              <Input
                v-model="baseRefDraft"
                type="text"
                class="h-8 w-full font-mono text-xs"
                :placeholder="t('worktrees.create.baseRefPlaceholder')"
              />
            </label>
          </div>

          <p
            v-if="targetPathPreview"
            class="truncate rounded-md bg-secondary/50 px-2 py-1 font-mono text-[10.5px] text-muted-foreground"
            :title="targetPathPreview"
          >
            {{ targetPathPreview }}
          </p>

          <label class="flex items-start gap-2 text-[11px] text-foreground">
            <input
              v-model="autoStartDocker"
              type="checkbox"
              class="mt-0.5 accent-primary"
            />
            <span>{{ t("worktrees.create.autoStartDocker") }}</span>
          </label>

          <div class="flex flex-wrap items-center justify-end gap-2">
            <Button
              type="submit"
              size="sm"
              class="h-7 text-xs"
              :disabled="creating || !branchDraft.trim()"
            >
              {{ t("worktrees.create.submit") }}
            </Button>
          </div>
        </form>
      </div>
    </DialogContent>
  </Dialog>
</template>
