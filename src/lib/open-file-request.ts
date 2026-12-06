// Cross-view request bus for opening a file or directory in the right Files drawer
// (e.g. Cmd/Ctrl+click on a file path inside an assistant reply).
import { ref } from "vue";

export interface OpenFileRequest {
  /** Candidate relative or absolute path clicked by the user. */
  path: string;
  /** Optional root directory hint; defaults to the active workspace in App.vue. */
  rootPath?: string | null;
  /** Monotonic sequence so clicking the same path twice triggers again. */
  seq: number;
}

let nextSeq = 0;

export const pendingOpenFileRequest = ref<OpenFileRequest | null>(null);

export function requestOpenFileInDrawer(
  path: string,
  rootPath?: string | null,
): void {
  const trimmed = path.trim();
  if (trimmed === "") return;
  nextSeq += 1;
  pendingOpenFileRequest.value = {
    path: trimmed,
    rootPath: rootPath ?? null,
    seq: nextSeq,
  };
}
