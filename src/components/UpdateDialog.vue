<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref, watch } from "vue";
import { ArrowDownToLineIcon, ExternalLinkIcon, LoaderCircleIcon } from "@lucide/vue";
import { Alert, AlertDescription, AlertTitle } from "@/components/ui/alert";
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
import {
  commandErrorMessage,
  installUpdate,
  openExternalUrl,
  subscribeUpdaterProgress,
} from "@/contracts/commands";
import { copyTextToClipboard } from "@/lib/clipboard";
import type {
  UpdateInfo,
  UpdateInstallResult,
  UpdateProgressEvent,
} from "@/contracts/types";

const open = defineModel<boolean>("open", { default: false });

const props = defineProps<{
  info: UpdateInfo | null;
}>();

const installing = ref(false);
const error = ref<string | null>(null);
const progress = ref<UpdateProgressEvent | null>(null);
const manualInstall = ref<UpdateInstallResult | null>(null);
const manualCopied = ref(false);
let copiedTimer: number | null = null;
let unlistenProgress: (() => void) | null = null;
let disposed = false;

const progressPercent = computed<number | null>(() => {
  const p = progress.value;
  if (!p || !p.total || p.total <= 0) return null;
  return Math.min(100, Math.round((p.downloaded / p.total) * 100));
});

// Issue #6: a failed download is retryable. The same button starts the whole
// attempt again — a fresh download, not a cached failure — and says so.
const installLabel = computed(() => {
  if (installing.value) return "Updating…";
  if (manualInstall.value?.manualCommand) return "Downloaded";
  return error.value ? "Try again" : "Update now";
});

const stageLabel = computed(() => {
  const p = progress.value;
  if (!p) return "Preparing update…";
  switch (p.stage) {
    case "downloading": {
      const mb = (p.downloaded / (1024 * 1024)).toFixed(1);
      const totalMb = p.total ? ` / ${(p.total / (1024 * 1024)).toFixed(1)} MB` : "";
      return `Downloading… ${mb} MB${totalMb}`;
    }
    case "verifying":
      return "Verifying SHA-256 checksum…";
    case "installing":
      return props.info?.assetName?.endsWith(".pkg.tar.zst")
        ? "Waiting for authorization or installing with pacman…"
        : "Installing update…";
    case "relaunching":
      return "Relaunching Nabla…";
    default:
      return p.message ?? "Updating…";
  }
});

async function handleInstall(): Promise<void> {
  if (!props.info || installing.value || manualInstall.value) return;
  installing.value = true;
  error.value = null;
  manualInstall.value = null;
  manualCopied.value = false;
  progress.value = {
    stage: "downloading",
    downloaded: 0,
    total: props.info.assetSize,
    message: null,
  };
  try {
    const result = await installUpdate(props.info);
    // Older Arch packages or systems without pkexec need the manual handoff.
    manualInstall.value = result.manualCommand
      ? { manualCommand: result.manualCommand, packagePath: result.packagePath }
      : null;
    // On Linux `.deb`, `xdg-open` hands off to the OS package installer without
    // exiting Nabla; unlock the dialog so the user is never stuck in a spinner.
    installing.value = false;
  } catch (err) {
    error.value = commandErrorMessage(err);
    installing.value = false;
  }
}

async function copyManualCommand(): Promise<void> {
  const command = manualInstall.value?.manualCommand;
  if (!command) return;
  manualCopied.value = await copyTextToClipboard(command);
  if (copiedTimer !== null) window.clearTimeout(copiedTimer);
  if (manualCopied.value) {
    copiedTimer = window.setTimeout(() => {
      manualCopied.value = false;
      copiedTimer = null;
    }, 1800);
  }
}

function openReleaseNotes(): void {
  if (props.info?.releaseUrl) {
    void openExternalUrl(props.info.releaseUrl).catch(() => {});
  }
}

onMounted(async () => {
  try {
    const off = await subscribeUpdaterProgress((ev) => {
      progress.value = ev;
    });
    if (disposed) {
      off();
      return;
    }
    unlistenProgress = off;
  } catch {
    // Progress events are best-effort; install still reports completion/error.
  }
});

onBeforeUnmount(() => {
  disposed = true;
  if (copiedTimer !== null) window.clearTimeout(copiedTimer);
  unlistenProgress?.();
  unlistenProgress = null;
});

// A reopened dialog belongs to the next attempt: the previous failure and its
// last progress frame must not read as the current state. A live install keeps
// its frame, since it is still the attempt on screen.
watch(open, (isOpen) => {
  if (!isOpen) return;
  error.value = null;
  manualInstall.value = null;
  manualCopied.value = false;
  if (!installing.value) progress.value = null;
});
</script>

<template>
  <Dialog v-model:open="open">
    <DialogContent v-if="info" class="sm:max-w-md">
      <DialogHeader>
        <DialogTitle class="flex items-center gap-2">
          <ArrowDownToLineIcon class="size-4 text-primary" />
          <span>Update available — v{{ info.latestVersion }}</span>
        </DialogTitle>
        <DialogDescription>
          Current version: <span class="font-mono">v{{ info.currentVersion }}</span>
          → <span class="font-mono text-foreground">v{{ info.latestVersion }}</span>
        </DialogDescription>
      </DialogHeader>

      <div
        v-if="info.notes"
        class="max-h-52 overflow-y-auto rounded-lg border border-border bg-secondary/40 p-3 text-xs whitespace-pre-wrap text-muted-foreground"
      >
        {{ info.notes }}
      </div>

      <div v-if="installing" class="space-y-1.5">
        <div class="flex items-center justify-between text-xs text-muted-foreground">
          <span class="flex items-center gap-1.5">
            <LoaderCircleIcon class="size-3.5 animate-spin text-primary" />
            {{ stageLabel }}
          </span>
          <span v-if="progressPercent !== null" class="font-mono tabular-nums">
            {{ progressPercent }}%
          </span>
        </div>
        <div class="h-1.5 w-full overflow-hidden rounded-full bg-muted">
          <div
            class="h-full rounded-full bg-primary transition-all"
            :style="{ width: `${progressPercent ?? 100}%` }"
          />
        </div>
      </div>

      <Alert v-if="info && !info.assetUrl">
        <AlertDescription class="text-xs">
          No compatible installer asset was found in this release for this
          platform. Open GitHub to download the right package manually.
        </AlertDescription>
      </Alert>

      <Alert v-if="manualInstall?.manualCommand" class="space-y-2">
        <AlertTitle>Finish installing with pacman</AlertTitle>
        <AlertDescription class="space-y-2 text-xs">
          <p>
            The package was downloaded and verified. Run this in a terminal to
            install it:
          </p>
          <code
            class="block overflow-x-auto rounded border border-border bg-secondary/50 p-2 font-mono text-[11px] break-all whitespace-pre-wrap text-foreground"
          >{{ manualInstall.manualCommand }}</code>
          <Button
            type="button"
            variant="outline"
            size="sm"
            @click="copyManualCommand"
          >
            {{ manualCopied ? "Copied" : "Copy command" }}
          </Button>
        </AlertDescription>
      </Alert>

      <Alert v-if="error" variant="destructive">
        <AlertDescription class="text-xs">{{ error }}</AlertDescription>
      </Alert>

      <DialogFooter class="flex items-center justify-between sm:justify-between">
        <Button
          type="button"
          variant="ghost"
          size="sm"
          class="gap-1.5 text-xs text-muted-foreground"
          :disabled="installing"
          @click="openReleaseNotes"
        >
          <ExternalLinkIcon class="size-3.5" />
          GitHub
        </Button>

        <div class="flex items-center gap-2">
          <DialogClose as-child>
            <Button type="button" variant="outline" size="sm" :disabled="installing">
              Later
            </Button>
          </DialogClose>
          <Button
            type="button"
            size="sm"
            :disabled="installing || !info.assetUrl || !!manualInstall?.manualCommand"
            @click="handleInstall"
          >
            {{ installLabel }}
          </Button>
        </div>
      </DialogFooter>
    </DialogContent>
  </Dialog>
</template>
